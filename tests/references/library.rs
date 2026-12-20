//! Public tests for `LibraryMetadata` and `CtMetadata` — small
//! embedded documents exercising normalization, lookup, identity
//! validation, and budget rollback per the T1 contract.

use core_rs::{Budget, CtMetadata, CtPackageId, EvaluationError, LibraryMetadata};

/// A minimal SDTMIG-shaped document: one `Special-Purpose` class
/// holding the DM dataset with three variables whose ordinals
/// reorder `USUBJID` first, `SEX` carrying a codelist link, and a
/// `_links.model` pointing at the sibling model document.
const IG_JSON: &str = r#"{
    "version": "3.4",
    "_links": {
        "self": {"href": "/mdr/sdtmig/3-4"},
        "model": {"href": "/mdr/sdtm/2-0"}
    },
    "classes": [
        {
            "name": "Special-Purpose",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "DM",
                    "ordinal": "1",
                    "label": "Demographics",
                    "datasetVariables": [
                        {
                            "name": "SEX",
                            "ordinal": "2",
                            "simpleDatatype": "Char",
                            "label": "Sex",
                            "role": "Record Qualifier",
                            "core": "Req",
                            "_links": {
                                "codelist": [
                                    {"href": "/mdr/ct/packages/sdtmct-2025-03-28/codelists/C66731"}
                                ]
                            }
                        },
                        {"name": "USUBJID", "ordinal": "1"},
                        {"name": "RACE", "ordinal": "2"}
                    ]
                }
            ]
        }
    ]
}"#;

/// The model the IG links to: a `Special-Purpose` class with a
/// `--SEQ` class variable plus a root-level DM dataset whose
/// `parentClass` title uses the `Special-Purpose Datasets` alias.
const MODEL_JSON: &str = r#"{
    "version": "2.0",
    "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
    "classes": [
        {
            "name": "Special-Purpose",
            "ordinal": "1",
            "classVariables": [
                {"name": "--SEQ", "ordinal": "1"}
            ]
        }
    ],
    "datasets": [
        {
            "name": "DM",
            "ordinal": "1",
            "datasetVariables": [
                {"name": "STUDYID", "ordinal": "1"},
                {"name": "USUBJID", "ordinal": "2"}
            ],
            "_links": {"parentClass": {"title": "Special-Purpose Datasets"}}
        }
    ]
}"#;

/// A model whose `Trial Design` class only matches the datasets'
/// `parentClass` title through its declared `label`; the model
/// lists the identical TE dataset both nested and at the root.
const MIRRORED_MODEL_JSON: &str = r#"{
    "version": "2.0",
    "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
    "classes": [
        {
            "name": "Trial Design",
            "ordinal": "1",
            "label": "Trial Design Model",
            "datasets": [
                {
                    "name": "TE",
                    "ordinal": 1,
                    "datasetVariables": [{"name": "TEST", "ordinal": 1}],
                    "_links": {
                        "self": {"href": "/mdr/sdtm/2-0/datasets/TE"},
                        "parentClass": {"title": "Trial Design Model"}
                    }
                }
            ]
        }
    ],
    "datasets": [
        {
            "name": "TE",
            "ordinal": 1,
            "datasetVariables": [{"name": "TEST", "ordinal": 1}],
            "_links": {
                "self": {"href": "/mdr/sdtm/2-0/datasets/TE"},
                "parentClass": {"title": "Trial Design Model"}
            }
        }
    ]
}"#;

/// A minimal `sdtmct-2025-03-28` package: a non-extensible SEX
/// codelist with one term carrying a synonym, an extensible list
/// with no terms, and a second list reusing submission value `M`.
const CT_JSON: &str = r#"{
    "version": "2025-03-28",
    "_links": {"self": {"href": "/mdr/ct/packages/sdtmct-2025-03-28"}},
    "codelists": [
        {
            "conceptId": "C66731",
            "submissionValue": "SEX",
            "name": "Sex",
            "extensible": "false",
            "terms": [
                {"conceptId": "C16576", "submissionValue": "M", "synonyms": ["Male"]}
            ]
        },
        {
            "conceptId": "COTHER",
            "submissionValue": "OTHER",
            "extensible": "true",
            "terms": []
        },
        {
            "conceptId": "C99999",
            "submissionValue": "SEX2",
            "terms": [
                {"conceptId": "C17000", "submissionValue": "M"}
            ]
        }
    ]
}"#;

#[test]
fn ig_normalizes_and_looks_up() {
    let metadata =
        LibraryMetadata::from_json("sdtmig", "3.4", IG_JSON, None, &Budget::default()).unwrap();
    assert_eq!(metadata.ig().product(), "sdtmig");
    assert_eq!(metadata.ig().version(), "3.4");
    assert!(metadata.model().is_none());

    let class = metadata.ig().class("special purpose").unwrap();
    assert_eq!(class.name, "SPECIAL PURPOSE");
    assert_eq!(class.ordinal, 1);
    assert!(metadata.ig().class("Events").is_none());

    assert_eq!(metadata.ig().domains().len(), 1);
    let domain = metadata.ig().domain("dm").unwrap();
    assert_eq!(domain.name, "DM");
    assert_eq!(domain.class, "SPECIAL PURPOSE");
    assert_eq!(domain.label.as_deref(), Some("Demographics"));
    assert!(metadata.ig().domain("AE").is_none());

    let names: Vec<&str> = domain
        .variables()
        .iter()
        .map(|variable| variable.name.as_str())
        .collect();
    assert_eq!(names, ["USUBJID", "SEX", "RACE"]);

    let sex = domain.variable("SEX").unwrap();
    assert_eq!(sex.ordinal, 2);
    assert_eq!(sex.label.as_deref(), Some("Sex"));
    assert_eq!(sex.data_type.as_deref(), Some("Char"));
    assert_eq!(sex.role.as_deref(), Some("Record Qualifier"));
    assert_eq!(sex.core.as_deref(), Some("Req"));
    assert_eq!(sex.codelist_codes, ["C66731"]);

    // Variable names match by exact bytes — `sex` misses `SEX`.
    assert!(domain.variable("sex").is_none());
    let usubjid = domain.variable("USUBJID").unwrap();
    assert_eq!(usubjid.ordinal, 1);
    assert_eq!(usubjid.codelist_codes, Vec::<String>::new());
    assert!(usubjid.label.is_none() && usubjid.core.is_none());
}

#[test]
fn model_document_binds_against_link() {
    let metadata = LibraryMetadata::from_json(
        "sdtmig",
        "3-4",
        IG_JSON,
        Some(MODEL_JSON),
        &Budget::default(),
    )
    .unwrap();
    let model = metadata.model().unwrap();
    assert_eq!(model.product(), "sdtm");
    assert_eq!(model.version(), "2.0");

    // The `Special-Purpose Datasets` parent title canonicalizes to
    // the declared `SPECIAL PURPOSE` class.
    let domain = model.domain("DM").unwrap();
    assert_eq!(domain.class, "SPECIAL PURPOSE");
    let variable_names: Vec<&str> = domain
        .variables()
        .iter()
        .map(|variable| variable.name.as_str())
        .collect();
    assert_eq!(variable_names, ["STUDYID", "USUBJID"]);

    let class = model.class("Special-Purpose Datasets").unwrap();
    assert_eq!(class.name, "SPECIAL PURPOSE");
    assert_eq!(class.variables()[0].name, "--SEQ");

    // A model link without a model body leaves `model()` None.
    let ig_only =
        LibraryMetadata::from_json("sdtmig", "3.4", IG_JSON, None, &Budget::default()).unwrap();
    assert!(ig_only.model().is_none());
}

/// A root dataset identical to its class-nested occurrence —
/// including its self link — resolves the class through the
/// declared label and collapses to one domain.
#[test]
fn model_root_dataset_mirrors_an_identical_nested_one() {
    let metadata = LibraryMetadata::from_json(
        "sdtmig",
        "3-4",
        IG_JSON,
        Some(MIRRORED_MODEL_JSON),
        &Budget::default(),
    )
    .unwrap();
    let model = metadata.model().unwrap();
    assert_eq!(model.domains().len(), 1);
    let domain = model.domain("TE").unwrap();
    assert_eq!(domain.class, "TRIAL DESIGN");
    let names: Vec<&str> = domain
        .variables()
        .iter()
        .map(|variable| variable.name.as_str())
        .collect();
    assert_eq!(names, ["TEST"]);
}

/// Duplicates that are not byte-identical pairs still reject: a
/// root dataset differing in one variable is not the same object,
/// and a single nested occurrence mirrors only a single root copy.
#[test]
fn model_root_duplicates_still_reject() {
    // The root TE's renamed variable makes it a different dataset.
    let mut document: serde_json::Value = serde_json::from_str(MIRRORED_MODEL_JSON).unwrap();
    document["datasets"][0]["datasetVariables"][0]["name"] = "OTHER".into();
    let renamed = serde_json::to_string(&document).unwrap();
    let error =
        LibraryMetadata::from_json("sdtmig", "3-4", IG_JSON, Some(&renamed), &Budget::default())
            .unwrap_err();
    assert!(
        matches!(error, EvaluationError::InvalidDefinition { .. }),
        "{error:?}"
    );

    // A second identical root copy has no unmirrored pair left.
    let mut document: serde_json::Value = serde_json::from_str(MIRRORED_MODEL_JSON).unwrap();
    let copy = document["datasets"][0].clone();
    document["datasets"].as_array_mut().unwrap().push(copy);
    let doubled = serde_json::to_string(&document).unwrap();
    let error =
        LibraryMetadata::from_json("sdtmig", "3-4", IG_JSON, Some(&doubled), &Budget::default())
            .unwrap_err();
    assert!(
        matches!(error, EvaluationError::InvalidDefinition { .. }),
        "{error:?}"
    );
}

#[test]
fn model_body_requires_ig_link() {
    let ig_no_link = r#"{"version": "3.4", "classes": []}"#;
    let error = LibraryMetadata::from_json(
        "sdtmig",
        "3.4",
        ig_no_link,
        Some(MODEL_JSON),
        &Budget::default(),
    )
    .unwrap_err();
    assert!(
        matches!(error, EvaluationError::InvalidDefinition { .. }),
        "{error:?}"
    );
}

#[test]
fn identity_mismatches_reject() {
    // Self link identifying another product or version.
    let self_wrong_product = IG_JSON.replace("/mdr/sdtmig/3-4", "/mdr/sdtm/3-4");
    let self_wrong_version = IG_JSON.replace("/mdr/sdtmig/3-4", "/mdr/sdtmig/3-5");
    // Model document version disagreeing with the IG's model link.
    let model_wrong_version = MODEL_JSON.replace("\"2.0\"", "\"1.9\"");
    // Model self links identifying another version or product.
    let model_self_wrong_version = MODEL_JSON.replace("/mdr/sdtm/2-0", "/mdr/sdtm/2-1");
    let model_self_wrong_product = MODEL_JSON.replace("/mdr/sdtm/2-0", "/mdr/adam/2-0");
    for (ig, product, version, model) in [
        // Declared version disagrees with the explicit one.
        (IG_JSON, "sdtmig", "3.5", None),
        (self_wrong_product.as_str(), "sdtmig", "3.4", None),
        (self_wrong_version.as_str(), "sdtmig", "3.4", None),
        (IG_JSON, "sdtmig", "3.4", Some(model_wrong_version.as_str())),
        (
            IG_JSON,
            "sdtmig",
            "3.4",
            Some(model_self_wrong_version.as_str()),
        ),
        (
            IG_JSON,
            "sdtmig",
            "3.4",
            Some(model_self_wrong_product.as_str()),
        ),
    ] {
        let error = LibraryMetadata::from_json(product, version, ig, model, &Budget::default())
            .unwrap_err();
        assert!(
            matches!(error, EvaluationError::InvalidDefinition { .. }),
            "{error:?}"
        );
    }
    // Malformed explicit version/product spellings reject up front.
    for (product, version) in [
        ("sdtmig", "3.x"),
        ("sdtmig", ""),
        ("", "3.4"),
        ("sdtmig//extra", "3.4"),
        ("sdtmig/", "3.4"),
        ("sdtmig", "v3.4"),
    ] {
        let result =
            LibraryMetadata::from_json(product, version, IG_JSON, None, &Budget::default());
        assert!(
            matches!(result, Err(EvaluationError::InvalidDefinition { .. })),
            "product {product:?} version {version:?}: {result:?}"
        );
    }
    // Product normalizes to lowercase ASCII — an uppercase explicit
    // spelling is valid.
    assert!(LibraryMetadata::from_json("SDTMIG", "3.4", IG_JSON, None, &Budget::default()).is_ok());
}

/// The integrated TIG self link carries its substandard:
/// `tig/<sub>` identities bind while a different declared
/// substandard rejects.
#[test]
fn integrated_tig_links_bind_their_substandard() {
    let ig = r#"{"version":"1-0","_links":{"self":{"href":"/mdr/integrated/tig/1-0/sdtm"}},"classes":[]}"#;
    let metadata =
        LibraryMetadata::from_json("tig/sdtm", "1-0", ig, None, &Budget::default()).unwrap();
    assert_eq!(metadata.ig().product(), "tig/sdtm");
    assert_eq!(metadata.ig().version(), "1.0");
    let error =
        LibraryMetadata::from_json("tig/send", "1-0", ig, None, &Budget::default()).unwrap_err();
    assert!(
        matches!(error, EvaluationError::InvalidDefinition { .. }),
        "{error:?}"
    );
}

#[test]
fn malformed_documents_reject() {
    for (label, json) in [
        ("not JSON", "{"),
        ("missing classes", r#"{"version": "3.4"}"#),
        ("classes wrong type", r#"{"version": "3.4", "classes": {}}"#),
        ("missing version", r#"{"classes": []}"#),
        (
            "blank class name",
            r#"{"version": "3.4", "classes": [{"name": "  ", "ordinal": "1"}]}"#,
        ),
        (
            "non-numeric ordinal",
            r#"{"version": "3.4", "classes": [{"name": "A", "ordinal": "x"}]}"#,
        ),
        (
            "float ordinal",
            r#"{"version": "3.4", "classes": [{"name": "A", "ordinal": 2.5}]}"#,
        ),
        (
            "wrong simpleDatatype type",
            r#"{"version": "3.4", "classes": [{"name": "A", "ordinal": "1", "datasets": [{"name": "DM", "ordinal": "1", "datasetVariables": [{"name": "V", "ordinal": "1", "simpleDatatype": 7}]}]}]}"#,
        ),
        (
            "duplicate property",
            r#"{"version": "3.4", "version": "3.4", "classes": []}"#,
        ),
        (
            "duplicate canonical class",
            r#"{"version": "3.4", "classes": [{"name": "Special-Purpose", "ordinal": "1"}, {"name": "SPECIAL PURPOSE", "ordinal": "2"}]}"#,
        ),
        (
            "duplicate domain",
            r#"{"version": "3.4", "classes": [{"name": "A", "ordinal": "1", "datasets": [{"name": "DM", "ordinal": "1"}, {"name": "dm", "ordinal": "2"}]}]}"#,
        ),
        (
            "duplicate variable in domain",
            r#"{"version": "3.4", "classes": [{"name": "A", "ordinal": "1", "datasets": [{"name": "DM", "ordinal": "1", "datasetVariables": [{"name": "V", "ordinal": "1"}, {"name": "V", "ordinal": "2"}]}]}]}"#,
        ),
        (
            "unresolvable parent class",
            r#"{"version": "3.4", "classes": [{"name": "Events", "ordinal": "1"}], "datasets": [{"name": "DM", "ordinal": "1", "_links": {"parentClass": {"title": "Special-Purpose"}}}]}"#,
        ),
        (
            "root dataset without parent",
            r#"{"version": "3.4", "classes": [{"name": "A", "ordinal": "1"}], "datasets": [{"name": "DM", "ordinal": "1"}]}"#,
        ),
    ] {
        let result = LibraryMetadata::from_json("sdtmig", "3.4", json, None, &Budget::default());
        assert!(
            matches!(result, Err(EvaluationError::InvalidDefinition { .. })),
            "{label}: {result:?}"
        );
    }
    // The same variable name in a *different* scope is legitimate.
    let shared = r#"{"version": "3.4", "classes": [{"name": "A", "ordinal": "1", "classVariables": [{"name": "V", "ordinal": "1"}], "datasets": [{"name": "DM", "ordinal": "1", "datasetVariables": [{"name": "V", "ordinal": "1"}]}]}]}"#;
    assert!(LibraryMetadata::from_json("sdtmig", "3.4", shared, None, &Budget::default()).is_ok());
}

#[test]
fn library_budget_limits_and_rollback() {
    // A tiny working limit fails during parse scratch reservation.
    let budget = Budget::new(Some(64), None);
    assert!(matches!(
        LibraryMetadata::from_json("sdtmig", "3.4", IG_JSON, None, &budget),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(budget.usage(), (0, 0));

    // A budget that parses but cannot hold a duplicate-key build
    // releases everything on the late failure.
    let duplicate = r#"{"version": "3.4", "classes": [{"name": "A", "ordinal": "1", "datasets": [{"name": "DM", "ordinal": "1"}, {"name": "dm", "ordinal": "2"}]}]}"#;
    let budget = Budget::default();
    let error = LibraryMetadata::from_json("sdtmig", "3.4", duplicate, None, &budget).unwrap_err();
    assert!(matches!(error, EvaluationError::InvalidDefinition { .. }));
    assert_eq!(budget.usage(), (0, 0));

    // A successful load holds a working reservation until dropped.
    let budget = Budget::default();
    let metadata =
        LibraryMetadata::from_json("sdtmig", "3.4", IG_JSON, Some(MODEL_JSON), &budget).unwrap();
    assert!(budget.usage().0 > 0);
    drop(metadata);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn ct_package_id_parses_and_validates() {
    let id = CtPackageId::parse("SDTMCT-2025-03-28").unwrap();
    assert_eq!(id.standard_type(), "sdtm");
    assert_eq!(id.date(), "2025-03-28");
    for package_id in [
        "",
        "sdtm-2025-03-28",
        "sdtmct-2025-2-30",
        "sdtmct-2025-02-30",
        "sdtmct-20250328",
        "sdtmct-0000-01-01",
        "sdtmct-2025-13-01",
        "ct-2025-03-28",
        "sdtmct-",
        "sdtm--xxct-2025-03-28",
    ] {
        assert!(
            matches!(
                CtPackageId::parse(package_id),
                Err(EvaluationError::InvalidDefinition { .. })
            ),
            "{package_id}"
        );
    }
}

#[test]
fn ct_normalizes_and_looks_up() {
    let metadata = CtMetadata::from_json("sdtmct-2025-03-28", CT_JSON, &Budget::default()).unwrap();
    assert_eq!(metadata.package_id(), "sdtmct-2025-03-28");
    assert_eq!(metadata.package().standard_type(), "sdtm");
    assert_eq!(metadata.package().date(), "2025-03-28");
    assert_eq!(metadata.codelists().len(), 3);

    let sex = metadata.codelist("C66731").unwrap();
    assert_eq!(sex.concept_id, "C66731");
    assert_eq!(sex.submission_value, "SEX");
    assert_eq!(sex.name.as_deref(), Some("Sex"));
    assert_eq!(sex.extensible, Some(false));
    assert_eq!(sex.terms().len(), 1);
    let term = sex.term_by_code("C16576").unwrap();
    assert_eq!(term.submission_value, "M");
    assert_eq!(term.synonyms, ["Male"]);
    let term = sex.term_by_submission_value("M").unwrap();
    assert_eq!(term.concept_id, "C16576");
    assert!(sex.term_by_submission_value("m").is_none());

    // A term-less codelist is retained; `extensible: "true"` reads true.
    let other = metadata.codelist("COTHER").unwrap();
    assert_eq!(other.extensible, Some(true));
    assert!(other.terms().is_empty());
    assert!(other.name.is_none());

    // The same submission value in another list is an independent term.
    let second = metadata.codelist("C99999").unwrap();
    assert_eq!(
        second.term_by_submission_value("M").unwrap().concept_id,
        "C17000"
    );

    assert!(metadata.codelist("C00000").is_none());
}

#[test]
fn ct_identity_mismatches_reject() {
    let wrong_date = CT_JSON.replace("\"2025-03-28\"", "\"2025-03-27\"");
    let wrong_full_id = CT_JSON.replace("\"2025-03-28\"", "\"adamct-2025-03-28\"");
    let wrong_self = CT_JSON.replace("sdtmct-2025-03-28\"}", "sdtmct-2024-09-27\"}");
    for (label, package_id, json) in [
        (
            "date in version disagrees",
            "sdtmct-2025-03-28",
            wrong_date.as_str(),
        ),
        (
            "full id in version disagrees",
            "sdtmct-2025-03-28",
            wrong_full_id.as_str(),
        ),
        (
            "self link names another package",
            "sdtmct-2025-03-28",
            wrong_self.as_str(),
        ),
    ] {
        let result = CtMetadata::from_json(package_id, json, &Budget::default());
        assert!(
            matches!(result, Err(EvaluationError::InvalidDefinition { .. })),
            "{label}: {result:?}"
        );
    }
    // A full-package-id `version` spelling of the same id is accepted.
    let full_version = CT_JSON.replace(
        "\"version\": \"2025-03-28\"",
        "\"version\": \"sdtmct-2025-03-28\"",
    );
    assert!(CtMetadata::from_json("sdtmct-2025-03-28", &full_version, &Budget::default()).is_ok());
    // A mixed-case self-link package id normalizes to the same id.
    let upper_self = CT_JSON.replace(
        "/mdr/ct/packages/sdtmct-2025-03-28",
        "/mdr/ct/packages/SDTMCT-2025-03-28",
    );
    assert!(CtMetadata::from_json("sdtmct-2025-03-28", &upper_self, &Budget::default()).is_ok());
    // No `version`/`_links` at all — the caller's id is authoritative.
    let bare = r#"{"codelists": []}"#;
    assert!(CtMetadata::from_json("sdtmct-2025-03-28", bare, &Budget::default()).is_ok());
}

#[test]
fn ct_malformed_documents_reject() {
    for (label, json) in [
        ("not JSON", "{"),
        ("missing codelists", r#"{"version": "2025-03-28"}"#),
        (
            "duplicate codelist code",
            r#"{"codelists": [{"conceptId": "C1", "submissionValue": "A"}, {"conceptId": "C1", "submissionValue": "B"}]}"#,
        ),
        (
            "duplicate term code in list",
            r#"{"codelists": [{"conceptId": "C1", "submissionValue": "A", "terms": [{"conceptId": "T1", "submissionValue": "X"}, {"conceptId": "T1", "submissionValue": "Y"}]}]}"#,
        ),
        (
            "duplicate term submission value in list",
            r#"{"codelists": [{"conceptId": "C1", "submissionValue": "A", "terms": [{"conceptId": "T1", "submissionValue": "X"}, {"conceptId": "T2", "submissionValue": "X"}]}]}"#,
        ),
        (
            "blank conceptId",
            r#"{"codelists": [{"conceptId": " ", "submissionValue": "A"}]}"#,
        ),
        (
            "blank submissionValue",
            r#"{"codelists": [{"conceptId": "C1", "submissionValue": ""}]}"#,
        ),
        (
            "nonboolean extensible",
            r#"{"codelists": [{"conceptId": "C1", "submissionValue": "A", "extensible": "maybe"}]}"#,
        ),
        (
            "wrong extensible type",
            r#"{"codelists": [{"conceptId": "C1", "submissionValue": "A", "extensible": true}]}"#,
        ),
    ] {
        let result = CtMetadata::from_json("sdtmct-2025-03-28", json, &Budget::default());
        assert!(
            matches!(result, Err(EvaluationError::InvalidDefinition { .. })),
            "{label}: {result:?}"
        );
    }
    // `extensible` accepts any ASCII case of true/false.
    let capitalized =
        r#"{"codelists": [{"conceptId": "C1", "submissionValue": "A", "extensible": "True"}]}"#;
    let metadata =
        CtMetadata::from_json("sdtmct-2025-03-28", capitalized, &Budget::default()).unwrap();
    assert_eq!(metadata.codelist("C1").unwrap().extensible, Some(true));
}

#[test]
fn ct_budget_limits_and_rollback() {
    let budget = Budget::new(Some(64), None);
    assert!(matches!(
        CtMetadata::from_json("sdtmct-2025-03-28", CT_JSON, &budget),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(budget.usage(), (0, 0));

    // A late duplicate-key failure releases the whole reservation.
    let duplicate = r#"{"codelists": [{"conceptId": "C1", "submissionValue": "A"}, {"conceptId": "C1", "submissionValue": "B"}]}"#;
    let budget = Budget::default();
    let error = CtMetadata::from_json("sdtmct-2025-03-28", duplicate, &budget).unwrap_err();
    assert!(matches!(error, EvaluationError::InvalidDefinition { .. }));
    assert_eq!(budget.usage(), (0, 0));

    let budget = Budget::default();
    let metadata = CtMetadata::from_json("sdtmct-2025-03-28", CT_JSON, &budget).unwrap();
    assert!(budget.usage().0 > 0);
    drop(metadata);
    assert_eq!(budget.usage(), (0, 0));
}

const MD_IG_JSON: &str = r#"{
    "version": "1.0",
    "_links": {"self": {"href": "/mdr/sdtmig-md/1-0"}},
    "classes": [
        {
            "name": "Findings",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "MD",
                    "ordinal": "1",
                    "datasetVariables": [{"name": "MDTEST", "ordinal": "1"}]
                }
            ]
        }
    ]
}"#;

#[test]
fn additional_libraries_normalize_keys_and_reject_duplicates() {
    let default =
        LibraryMetadata::from_json("sdtmig", "3-4", IG_JSON, None, &Budget::default()).unwrap();
    let additional =
        LibraryMetadata::from_json("sdtmig-md", "1-0", MD_IG_JSON, None, &Budget::default())
            .unwrap();
    let references = core_rs::ReferenceData::new()
        .with_library(default)
        .with_additional_library(additional)
        .unwrap();
    assert_eq!(references.additional_libraries().len(), 1);
    assert!(
        references
            .library_for_standard("STDTMIG", "3.4")
            .is_some_and(|library| library.ig().product() == "sdtmig"),
        "the upstream STDTMIG typo normalizes to sdtmig"
    );
    assert!(
        references
            .library_for_standard("SDTMIG-MD", "1-0")
            .is_some_and(|library| library.ig().product() == "sdtmig-md")
    );

    let duplicate =
        LibraryMetadata::from_json("SDTMIG", "3.4", IG_JSON, None, &Budget::default()).unwrap();
    let error = references
        .clone()
        .with_additional_library(duplicate)
        .unwrap_err();
    assert!(
        matches!(error, EvaluationError::InvalidDefinition { .. }),
        "duplicate normalized (product, version) is rejected: {error}"
    );
    assert!(
        error.to_string().contains("sdtmig") && error.to_string().contains("3.4"),
        "the diagnostic names the normalized key: {error}"
    );
}

//! The standalone CT package queries — `get_codelist_attributes`
//! and `valid_codelist_dates` — over small literal packages: two
//! SDTM versions sharing the `C85494` PKUNIT list with overlapping
//! units, an ADaM package, an empty-term list, and lists whose
//! `extensible` is absent or explicitly true.

use core_rs::operations::{
    CtAttribute, CtCondition, get_codelist_attributes, valid_codelist_dates,
};
use core_rs::{Budget, CtMetadata, CtPackageId, EvaluationError};

/// SDTM 2024-09-27: `C85494` PKUNIT (`"mg"`,`"g"`), a
/// `extensible`-absent list, and an explicitly extensible list.
const SDTM_2024: &str = r#"{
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
        },
        {
            "conceptId": "C11111",
            "submissionValue": "NOEXT",
            "terms": [
                {"conceptId": "C90001", "submissionValue": "X"}
            ]
        },
        {
            "conceptId": "C22222",
            "submissionValue": "EXTYES",
            "extensible": "true",
            "terms": [
                {"conceptId": "C90002", "submissionValue": "Y"}
            ]
        }
    ]
}"#;

/// SDTM 2025-03-28: the same `C85494` PKUNIT plus `"kg"` — the
/// overlapping `"mg"`/`"g"` dedup against the older package — and
/// an empty-term list.
const SDTM_2025: &str = r#"{
    "version": "2025-03-28",
    "codelists": [
        {
            "conceptId": "C85494",
            "submissionValue": "PKUNIT",
            "extensible": "true",
            "terms": [
                {"conceptId": "C28253", "submissionValue": "mg"},
                {"conceptId": "C48155", "submissionValue": "g"},
                {"conceptId": "C48570", "submissionValue": "kg"}
            ]
        },
        {
            "conceptId": "C33333",
            "submissionValue": "EMPTY",
            "extensible": "false",
            "terms": []
        }
    ]
}"#;

/// An ADaM package — a different family entirely.
const ADAM: &str = r#"{
    "version": "2024-06-14",
    "codelists": [
        {
            "conceptId": "C44444",
            "submissionValue": "PARCAT",
            "extensible": "true",
            "terms": [
                {"conceptId": "C90003", "submissionValue": "A"}
            ]
        }
    ]
}"#;

fn package(package_id: &str, json: &str) -> CtMetadata {
    CtMetadata::from_json(package_id, json, &Budget::default()).expect("the fixture parses")
}

fn sdtm_2024() -> CtMetadata {
    package("sdtmct-2024-09-27", SDTM_2024)
}

fn sdtm_2025() -> CtMetadata {
    package("sdtmct-2025-03-28", SDTM_2025)
}

fn adam() -> CtMetadata {
    package("adamct-2024-06-14", ADAM)
}

fn conditions(pairs: &[(&str, Option<&str>)]) -> Vec<CtCondition> {
    pairs
        .iter()
        .map(|(name, value)| CtCondition::parse(name, *value).unwrap())
        .collect()
}

#[test]
fn term_signification_selects_overlapping_units_once() {
    // The CORE-900001 shape: `Term Signification` of the `C85494`
    // PKUNIT list. Both versions contribute — the shared units
    // dedup to their first occurrence.
    let list = get_codelist_attributes(
        &[&sdtm_2024(), &sdtm_2025()],
        CtAttribute::TermSignification,
        &conditions(&[("Codelist Code", Some("C85494"))]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(list.values(), &["mg", "g", "kg"]);

    // Each version selected separately keeps its own terms.
    let list = get_codelist_attributes(
        &[&sdtm_2024()],
        CtAttribute::TermSignification,
        &conditions(&[("Codelist Code", Some("C85494"))]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(list.values(), &["mg", "g"]);
    let list = get_codelist_attributes(
        &[&sdtm_2025()],
        CtAttribute::TermSignification,
        &conditions(&[("Codelist Code", Some("C85494"))]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(list.values(), &["mg", "g", "kg"]);

    // `Term CCODE` flattens the same terms' concept ids.
    let list = get_codelist_attributes(
        &[&sdtm_2024()],
        CtAttribute::TermCcode,
        &conditions(&[("Codelist Code", Some("C85494"))]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(list.values(), &["C28253", "C48155"]);
}

#[test]
fn codelist_code_keeps_empty_term_lists() {
    // `Codelist Code` emits one value per matching list — the
    // empty-term `C33333` list counts too.
    let list = get_codelist_attributes(
        &[&sdtm_2025()],
        CtAttribute::CodelistCode,
        &conditions(&[("Extensible", Some("No"))]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(list.values(), &["C33333"]);
}

#[test]
fn extensible_conditions_distinguish_absent_from_false() {
    // `Extensible: No` selects the declared `false` list only —
    // an absent `extensible` is not `false`.
    let list = get_codelist_attributes(
        &[&sdtm_2025(), &sdtm_2024()],
        CtAttribute::CodelistCode,
        &conditions(&[("Extensible", Some("No"))]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(list.values(), &["C33333"]);

    // The explicit null selects only absent `extensible` — `C11111`
    // here, not the `false` `C33333`.
    let list = get_codelist_attributes(
        &[&sdtm_2025(), &sdtm_2024()],
        CtAttribute::CodelistCode,
        &conditions(&[("Extensible", None)]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(list.values(), &["C11111"]);

    // `Yes` matches declared `true` lists across packages.
    let list = get_codelist_attributes(
        &[&sdtm_2025(), &sdtm_2024()],
        CtAttribute::CodelistCode,
        &conditions(&[("Extensible", Some("Yes"))]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(list.values(), &["C85494", "C22222"]);
}

#[test]
fn standard_type_matches_family_case_insensitively() {
    let list = get_codelist_attributes(
        &[&sdtm_2024(), &adam()],
        CtAttribute::CodelistCode,
        &conditions(&[("Standard Type", Some("SDTM"))]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(list.values(), &["C85494", "C11111", "C22222"]);
}

#[test]
fn null_and_conflicting_conditions_select_nothing() {
    // A null `Codelist Code` never equals a stored code.
    let list = get_codelist_attributes(
        &[&sdtm_2024()],
        CtAttribute::CodelistCode,
        &conditions(&[("Codelist Code", None)]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(list.values(), &[] as &[String]);

    // Repeated keys AND — conflicting values yield no list.
    let list = get_codelist_attributes(
        &[&sdtm_2024()],
        CtAttribute::CodelistCode,
        &conditions(&[
            ("Codelist Code", Some("C85494")),
            ("Codelist Code", Some("C00000")),
        ]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(list.values(), &[] as &[String]);
}

#[test]
fn invalid_parameters_reject() {
    assert!(matches!(
        CtAttribute::parse("term signification"),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert!(matches!(
        CtAttribute::parse("Label"),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert!(matches!(
        CtCondition::parse("Codelist", Some("x")),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert!(matches!(
        CtCondition::parse("Extensible", Some("true")),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

#[test]
fn empty_input_returns_empty() {
    // An explicitly empty package list is an empty result, never a
    // default fetch.
    let list =
        get_codelist_attributes(&[], CtAttribute::CodelistCode, &[], &Budget::default()).unwrap();
    assert_eq!(list.values(), &[] as &[String]);
}

#[test]
fn valid_dates_catalog_sorts_dedups_and_filters() {
    // Unsorted input across families; the shared date dedups; one
    // id exists only as a parsed id — no package body is needed.
    let packages: Vec<CtPackageId> = [
        "sdtmct-2025-03-28",
        "adamct-2024-06-14",
        "sdtmct-2024-09-27",
        "cdashct-2025-03-28",
        "sdtmct-2024-09-27",
        "sendct-2020-01-01",
    ]
    .iter()
    .map(|id| CtPackageId::parse(id).unwrap())
    .collect();

    // The default `sdtmig` selects the `sdtm` family only, sorted.
    let list = valid_codelist_dates(&packages, Some("sdtmig"), None, &Budget::default()).unwrap();
    assert_eq!(list.values(), &["2024-09-27", "2025-03-28"]);

    // The bare family name works too.
    let list = valid_codelist_dates(&packages, Some("SDTM"), None, &Budget::default()).unwrap();
    assert_eq!(list.values(), &["2024-09-27", "2025-03-28"]);

    // An explicit type list overrides the standard — case
    // insensitive, cross-family.
    let types: Vec<String> = vec!["SDTM".to_string(), "CDASH".to_string()];
    let list =
        valid_codelist_dates(&packages, Some("sdtmig"), Some(&types), &Budget::default()).unwrap();
    assert_eq!(list.values(), &["2024-09-27", "2025-03-28"]);

    // An explicitly empty type list selects nothing.
    let empty: Vec<String> = vec![];
    let list =
        valid_codelist_dates(&packages, Some("sdtmig"), Some(&empty), &Budget::default()).unwrap();
    assert_eq!(list.values(), &[] as &[String]);

    // A well-formed family no package carries yields empty — no
    // widening to all packages.
    let types: Vec<String> = vec!["CDISC".to_string()];
    let list =
        valid_codelist_dates(&packages, Some("sdtmig"), Some(&types), &Budget::default()).unwrap();
    assert_eq!(list.values(), &[] as &[String]);

    // Neither a standard nor package types is a missing reference.
    assert!(matches!(
        valid_codelist_dates(&packages, None, None, &Budget::default()),
        Err(EvaluationError::MissingReference { .. })
    ));
}

#[test]
fn budget_failure_leaves_no_leak() {
    // A zero working/result budget fails — nothing leaks.
    let packages = [sdtm_2024()];
    assert!(matches!(
        get_codelist_attributes(
            &[&packages[0]],
            CtAttribute::TermSignification,
            &conditions(&[("Codelist Code", Some("C85494"))]),
            &Budget::new(Some(0), Some(0)),
        ),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert!(matches!(
        valid_codelist_dates(
            &[CtPackageId::parse("sdtmct-2025-03-28").unwrap()],
            Some("sdtmig"),
            None,
            &Budget::new(Some(0), Some(0)),
        ),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    // After the failed calls the budget still allows new work.
    let budget = Budget::new(Some(0), Some(0));
    let _ = get_codelist_attributes(&[&packages[0]], CtAttribute::CodelistCode, &[], &budget);
    assert_eq!(budget.usage(), (0, 0));
}

// ---------------------------------------------------------------------
// `codelist_terms` / `codelist_extensible` — fixed single-package reads
// ---------------------------------------------------------------------

use core_rs::operations::{CodelistLevel, CodelistReturnType, codelist_extensible, codelist_terms};

/// One package with an extensible `PKUNIT` list, a list whose
/// `extensible` is absent, an explicitly non-extensible empty-term
/// list, and a term-sharing pair pinning order and cross-list
/// duplicates.
const FIXED: &str = r#"{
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
        },
        {
            "conceptId": "C11111",
            "submissionValue": "NOEXT",
            "terms": [
                {"conceptId": "C90001", "submissionValue": "X"}
            ]
        },
        {
            "conceptId": "C22222",
            "submissionValue": "EXFALSE",
            "extensible": "false",
            "terms": []
        },
        {
            "conceptId": "C33333",
            "submissionValue": "DUP",
            "extensible": "false",
            "terms": [
                {"conceptId": "C91001", "submissionValue": "A"},
                {"conceptId": "C91002", "submissionValue": "B"}
            ]
        },
        {
            "conceptId": "C34444",
            "submissionValue": "DUP2",
            "extensible": "false",
            "terms": [
                {"conceptId": "C91001", "submissionValue": "A"},
                {"conceptId": "C91003", "submissionValue": "C"}
            ]
        }
    ]
}"#;

/// A package whose `pkunit`/`PKUNIT` pair collides under the
/// case-insensitive `codelist_terms` comparison while staying
/// distinct under the exact `codelist_extensible` one, plus an
/// exact duplicate pair.
const COLLIDING: &str = r#"{
    "version": "2024-09-27",
    "codelists": [
        {
            "conceptId": "C85494",
            "submissionValue": "PKUNIT",
            "extensible": "true",
            "terms": []
        },
        {
            "conceptId": "C44444",
            "submissionValue": "pkunit",
            "extensible": "false",
            "terms": []
        },
        {
            "conceptId": "C55555",
            "submissionValue": "TWICE",
            "extensible": "true",
            "terms": []
        },
        {
            "conceptId": "C66666",
            "submissionValue": "TWICE",
            "extensible": "false",
            "terms": []
        }
    ]
}"#;

fn fixed() -> CtMetadata {
    package("sdtmct-2024-09-27", FIXED)
}

fn colliding() -> CtMetadata {
    package("sdtmct-2024-09-27", COLLIDING)
}

fn names_of(values: &[String]) -> Vec<String> {
    values.to_vec()
}

fn terms(
    package: &CtMetadata,
    codelists: &[&str],
    level: CodelistLevel,
    returntype: CodelistReturnType,
) -> Result<Vec<String>, EvaluationError> {
    let owned: Vec<String> = codelists.iter().map(|name| name.to_string()).collect();
    codelist_terms(package, &owned, level, returntype, &Budget::default())
        .map(|list| names_of(list.values()))
}

#[test]
fn codelist_terms_covers_the_four_level_returntype_combinations() {
    let package = fixed();
    assert_eq!(
        terms(
            &package,
            &["PKUNIT"],
            CodelistLevel::Term,
            CodelistReturnType::Value
        )
        .unwrap(),
        ["mg", "g"]
    );
    assert_eq!(
        terms(
            &package,
            &["PKUNIT"],
            CodelistLevel::Term,
            CodelistReturnType::Code
        )
        .unwrap(),
        ["C28253", "C48155"]
    );
    // The codelist level emits one value per list — the empty-term
    // list counts too.
    assert_eq!(
        terms(
            &package,
            &["PKUNIT", "EXFALSE"],
            CodelistLevel::Codelist,
            CodelistReturnType::Value
        )
        .unwrap(),
        ["PKUNIT", "EXFALSE"]
    );
    assert_eq!(
        terms(
            &package,
            &["EXFALSE"],
            CodelistLevel::Codelist,
            CodelistReturnType::Code
        )
        .unwrap(),
        ["C22222"]
    );
}

#[test]
fn codelist_terms_keeps_request_order_declaration_order_and_duplicates() {
    let package = fixed();
    // Request order decides the list order — not document order.
    assert_eq!(
        terms(
            &package,
            &["NOEXT", "PKUNIT"],
            CodelistLevel::Term,
            CodelistReturnType::Value
        )
        .unwrap(),
        ["X", "mg", "g"]
    );
    // Declaration order is preserved and values repeated across
    // two requested lists are not deduplicated.
    assert_eq!(
        terms(
            &package,
            &["DUP"],
            CodelistLevel::Term,
            CodelistReturnType::Value
        )
        .unwrap(),
        ["A", "B"]
    );
    assert_eq!(
        terms(
            &package,
            &["DUP", "DUP2"],
            CodelistLevel::Term,
            CodelistReturnType::Value
        )
        .unwrap(),
        ["A", "B", "A", "C"]
    );
    assert_eq!(
        terms(
            &package,
            &["DUP", "DUP2"],
            CodelistLevel::Term,
            CodelistReturnType::Code
        )
        .unwrap(),
        ["C91001", "C91002", "C91001", "C91003"]
    );
    // A repeated request contributes the list twice.
    assert_eq!(
        terms(
            &package,
            &["PKUNIT", "pkunit"],
            CodelistLevel::Term,
            CodelistReturnType::Value
        )
        .unwrap(),
        ["mg", "g", "mg", "g"]
    );
}

#[test]
fn codelist_terms_matches_names_ascii_case_insensitively() {
    let package = fixed();
    assert_eq!(
        terms(
            &package,
            &["pkunit"],
            CodelistLevel::Term,
            CodelistReturnType::Value
        )
        .unwrap(),
        ["mg", "g"]
    );
    assert_eq!(
        terms(
            &package,
            &["PkUnit"],
            CodelistLevel::Codelist,
            CodelistReturnType::Code
        )
        .unwrap(),
        ["C85494"]
    );
}

#[test]
fn codelist_terms_empty_term_list_is_an_empty_result_not_an_error() {
    let package = fixed();
    assert_eq!(
        terms(
            &package,
            &["EXFALSE"],
            CodelistLevel::Term,
            CodelistReturnType::Value
        )
        .unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn codelist_terms_unknown_and_ambiguous_names() {
    let package = fixed();
    assert!(matches!(
        terms(
            &package,
            &["NOSUCH"],
            CodelistLevel::Term,
            CodelistReturnType::Value
        ),
        Err(EvaluationError::MissingReference { .. })
    ));
    // An empty request is a definition error, not an empty result.
    assert!(matches!(
        terms(
            &package,
            &[],
            CodelistLevel::Term,
            CodelistReturnType::Value
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    // The case-colliding pair resolves neither spelling — both
    // match under the insensitive comparison.
    let colliding = colliding();
    assert!(matches!(
        terms(
            &colliding,
            &["PKUNIT"],
            CodelistLevel::Term,
            CodelistReturnType::Value
        ),
        Err(EvaluationError::UnresolvedReference { .. })
    ));
    assert!(matches!(
        terms(
            &colliding,
            &["pkunit"],
            CodelistLevel::Codelist,
            CodelistReturnType::Code
        ),
        Err(EvaluationError::UnresolvedReference { .. })
    ));
}

#[test]
fn codelist_terms_rejects_unadopted_level_and_returntype() {
    for (level, returntype) in [
        ("term", "decode"),
        ("Terms", "value"),
        ("codelist", "Code"),
        ("", "value"),
    ] {
        let level_result = CodelistLevel::parse(level);
        let returntype_result = CodelistReturnType::parse(returntype);
        assert!(
            level_result.is_err() || returntype_result.is_err(),
            "{level}/{returntype} must reject"
        );
    }
    assert!(matches!(
        CodelistLevel::parse("term"),
        Ok(CodelistLevel::Term)
    ));
    assert!(matches!(
        CodelistReturnType::parse("code"),
        Ok(CodelistReturnType::Code)
    ));
}

#[test]
fn codelist_extensible_reads_the_flag_exactly() {
    let package = fixed();
    assert_eq!(codelist_extensible(&package, "PKUNIT").unwrap(), Some(true));
    assert_eq!(
        codelist_extensible(&package, "EXFALSE").unwrap(),
        Some(false)
    );
    // An absent `extensible` attribute is a typed null — distinct
    // from `false`.
    assert_eq!(codelist_extensible(&package, "NOEXT").unwrap(), None);
    // The exact comparison does not fold case.
    assert!(matches!(
        codelist_extensible(&package, "pkunit"),
        Err(EvaluationError::MissingReference { .. })
    ));
    assert!(matches!(
        codelist_extensible(&package, "NOSUCH"),
        Err(EvaluationError::MissingReference { .. })
    ));
    // Exact duplicate submission values are ambiguous.
    let colliding = colliding();
    assert!(matches!(
        codelist_extensible(&colliding, "TWICE"),
        Err(EvaluationError::UnresolvedReference { .. })
    ));
    // The case-distinct pair stays resolvable under the exact
    // comparison — each spelling picks its own list.
    assert_eq!(
        codelist_extensible(&colliding, "PKUNIT").unwrap(),
        Some(true)
    );
    assert_eq!(
        codelist_extensible(&colliding, "pkunit").unwrap(),
        Some(false)
    );
}

#[test]
fn codelist_terms_reservation_releases_on_drop() {
    let package = fixed();
    let budget = Budget::new(None, None);
    assert_eq!(budget.usage(), (0, 0));
    let list = codelist_terms(
        &package,
        &["PKUNIT".to_string()],
        CodelistLevel::Term,
        CodelistReturnType::Value,
        &budget,
    )
    .unwrap();
    let (working, result) = budget.usage();
    assert_eq!(working, 0);
    assert!(result > 0);
    drop(list);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn codelist_terms_zero_budget_fails_without_leaking() {
    let package = fixed();
    let budget = Budget::new(Some(0), Some(0));
    assert!(matches!(
        codelist_terms(
            &package,
            &["PKUNIT".to_string()],
            CodelistLevel::Term,
            CodelistReturnType::Value,
            &budget,
        ),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(budget.usage(), (0, 0));
    // A resolution failure before any result reservation leaves no
    // charge either.
    let _ = codelist_terms(
        &package,
        &["NOSUCH".to_string()],
        CodelistLevel::Term,
        CodelistReturnType::Value,
        &budget,
    );
    assert_eq!(budget.usage(), (0, 0));
}

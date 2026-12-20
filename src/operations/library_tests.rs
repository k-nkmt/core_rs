use super::*;
use crate::reference::library::is_supplemental_domain_code;

/// A minimal IG/model pair whose only domain record is `SUPPQUAL`
/// under the `Relationship` class with the ten supplemental
/// variables in ordinal order.
const SUPPQUAL_IG_JSON: &str = r#"{
    "version": "3.4",
    "_links": {
        "self": {"href": "/mdr/sdtmig/3-4"},
        "model": {"href": "/mdr/sdtm/2-0"}
    },
    "classes": [
        {
            "name": "Relationship",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "SUPPQUAL",
                    "ordinal": "1",
                    "label": "Supplemental Qualifiers",
                    "datasetVariables": [
                        {"name": "STUDYID", "ordinal": "1", "simpleDatatype": "Char"},
                        {"name": "RDOMAIN", "ordinal": "2", "simpleDatatype": "Char"},
                        {"name": "USUBJID", "ordinal": "3", "simpleDatatype": "Char"},
                        {"name": "IDVAR", "ordinal": "4", "simpleDatatype": "Char"},
                        {"name": "IDVARVAL", "ordinal": "5", "simpleDatatype": "Char"},
                        {"name": "QNAM", "ordinal": "6", "simpleDatatype": "Char"},
                        {"name": "QLABEL", "ordinal": "7", "simpleDatatype": "Char"},
                        {"name": "QVAL", "ordinal": "8", "simpleDatatype": "Char"},
                        {"name": "QORIG", "ordinal": "9", "simpleDatatype": "Char"},
                        {"name": "QEVAL", "ordinal": "10", "simpleDatatype": "Char"}
                    ]
                }
            ]
        }
    ]
}"#;

const SUPPQUAL_MODEL_JSON: &str = r#"{
    "version": "2.0",
    "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
    "classes": [{"name": "Relationship", "ordinal": "1"}],
    "datasets": [
        {
            "name": "SUPPQUAL",
            "ordinal": "1",
            "datasetVariables": [
                {"name": "STUDYID", "ordinal": "1", "simpleDatatype": "Char", "role": "Identifier"},
                {"name": "RDOMAIN", "ordinal": "2", "simpleDatatype": "Char", "role": "Identifier"},
                {"name": "USUBJID", "ordinal": "3", "simpleDatatype": "Char", "role": "Identifier"},
                {"name": "IDVAR", "ordinal": "4", "simpleDatatype": "Char", "role": "Identifier"},
                {"name": "IDVARVAL", "ordinal": "5", "simpleDatatype": "Char", "role": "Identifier"},
                {"name": "QNAM", "ordinal": "6", "simpleDatatype": "Char", "role": "Record Qualifier"},
                {"name": "QLABEL", "ordinal": "7", "simpleDatatype": "Char", "role": "Record Qualifier"},
                {"name": "QVAL", "ordinal": "8", "simpleDatatype": "Char", "role": "Record Qualifier"},
                {"name": "QORIG", "ordinal": "9", "simpleDatatype": "Char", "role": "Record Qualifier"},
                {"name": "QEVAL", "ordinal": "10", "simpleDatatype": "Char", "role": "Record Qualifier"}
            ],
            "_links": {"parentClass": {"title": "Relationship"}}
        }
    ]
}"#;

fn supplemental_library() -> LibraryMetadata {
    LibraryMetadata::from_json(
        "sdtmig",
        "3.4",
        SUPPQUAL_IG_JSON,
        Some(SUPPQUAL_MODEL_JSON),
        &Budget::default(),
    )
    .expect("the fixture parses")
}

#[test]
fn is_supplemental_domain_code_covers_supp_and_sq_prefixes() {
    for code in ["SUPPAE", "suppdm", "SUPPLB", "SQAE", "sqxx"] {
        assert!(is_supplemental_domain_code(code), "{code}");
    }
    // `SUPPQUAL` matches the `SUPP*` shape but never needs the
    // fallback — its direct library record resolves first.
    assert!(is_supplemental_domain_code("SUPPQUAL"));
    for code in ["AE", "LB", "SUPP", "SQ", "S", ""] {
        assert!(!is_supplemental_domain_code(code), "{code}");
    }
}

#[test]
fn get_model_column_order_resolves_supp_domains_through_suppqual() {
    let library = supplemental_library();
    let budget = Budget::default();
    let expected = [
        "STUDYID", "RDOMAIN", "USUBJID", "IDVAR", "IDVARVAL", "QNAM", "QLABEL", "QVAL", "QORIG",
        "QEVAL",
    ];
    for domain in ["SUPPAE", "suppdm", "SQDS"] {
        let order = get_model_column_order(&library, domain, None, &budget)
            .unwrap_or_else(|error| panic!("{domain}: {error}"));
        let names: Vec<&str> = order.values().iter().map(String::as_str).collect();
        assert_eq!(names, expected, "{domain} must resolve through SUPPQUAL");
    }
    // The canonical record itself keeps working, and a truly unknown
    // domain still yields an empty list.
    let direct = get_model_column_order(&library, "SUPPQUAL", None, &budget).unwrap();
    assert_eq!(direct.values().len(), 10);
    assert!(
        get_model_column_order(&library, "AE", None, &budget)
            .unwrap()
            .values()
            .is_empty()
    );
}

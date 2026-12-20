//! Define-XML codelist normalization plus the
//! `define_extended_terms_in_ct` direct query — the
//! `def:ExtendedValue="Yes"` terms of each named, C-coded
//! `CodeList` checked against the matching CT list in the provided
//! packages: exact submission value, a `;`-split/space-trimmed
//! synonym part, or the whole-subpart form for a combined
//! submission value.

use core_rs::operations::{define_extended_terms_in_ct, define_extensible_codelists};
use core_rs::{Budget, CtMetadata, DefineMetadata, ExternalDictionaryType};
use std::sync::Arc;

/// Define-XML 2.1: `ItemRef` role/`def:HasNoData`/`CodeListRef`
/// normalization and one extension-carrying `CodeList` — a
/// decoy-context `Alias` ahead of the `nci:ExtCodeID` one, mixed
/// `CodeListItem`/`EnumeratedItem` terms, an unnamespaced
/// `ExtendedValue` decoy, and a lowercase `yes` decoy; plus an
/// `ExternalCodeList`-only list (no `Name`) and a
/// `CodeListRef` to a missing target.
const V21: &str = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1">
<ItemGroupDef OID="IG.AE" Name="AE">
  <ItemRef ItemOID="IT.AETERM" Mandatory="No" OrderNumber="1" Role="Result Qualifier" def:HasNoData="Yes"/>
  <ItemRef ItemOID="IT.AESEV" Mandatory="No" OrderNumber="2" Role="Variable Qualifier"/>
  <ItemRef ItemOID="IT.AELLT" Mandatory="No" OrderNumber="3" def:HasNoData=""/>
</ItemGroupDef>
<ItemGroupDef OID="IG.DM" Name="DM">
  <ItemRef ItemOID="IT.AETERM" Mandatory="Yes" OrderNumber="1" Role="Identifier"/>
</ItemGroupDef>
<ItemDef OID="IT.AETERM" Name="AETERM" DataType="text">
  <CodeListRef CodeListOID="CL.NVTESTCD"/>
</ItemDef>
<ItemDef OID="IT.AESEV" Name="AESEV" DataType="text">
  <CodeListRef CodeListOID="CL.MISSING"/>
</ItemDef>
<ItemDef OID="IT.AELLT" Name="AELLT" DataType="text"/>
<CodeList OID="CL.NVTESTCD" Name="Nervous System Test Code" DataType="text">
  <CodeListItem CodedValue="INTP" OrderNumber="1" def:ExtendedValue="Yes">
    <Alias Context="nci:ExtCodeID" Name="C11111"/>
  </CodeListItem>
  <CodeListItem CodedValue="ORD" OrderNumber="2"/>
  <EnumeratedItem CodedValue="alias" OrderNumber="3" def:ExtendedValue="Yes"/>
  <EnumeratedItem CodedValue="bacteriophage" OrderNumber="4" def:ExtendedValue="Yes"/>
  <EnumeratedItem CodedValue="MISSINGX" OrderNumber="5" def:ExtendedValue="Yes"/>
  <EnumeratedItem CodedValue="LOWER" OrderNumber="6" def:ExtendedValue="yes"/>
  <CodeListItem CodedValue="OTHER" OrderNumber="7" ExtendedValue="Yes"/>
  <CodeListItem CodedValue="" OrderNumber="8" def:ExtendedValue="Yes"/>
  <Alias Context="other:Context" Name="C00000"/>
  <Alias Context="nci:ExtCodeID" Name="C22222"/>
</CodeList>
<CodeList OID="CL.EXT">
  <ExternalCodeList Dictionary="LOINC" Version="2.70"/>
</CodeList>
</MetaDataVersion></Study></ODM>"#;

/// The same `CodeList` carried under the Define-XML 2.0 namespace —
/// `def:ExtendedValue` there means `def/v2.0`.
const V20_EXT: &str = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.0">
<Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.0">
<ItemGroupDef OID="IG.AE" Name="AE">
  <ItemRef ItemOID="IT.AETERM" Mandatory="No" OrderNumber="1" Role="Result Qualifier"/>
</ItemGroupDef>
<ItemDef OID="IT.AETERM" Name="AETERM" DataType="text">
  <CodeListRef CodeListOID="CL.NVTESTCD"/>
</ItemDef>
<CodeList OID="CL.NVTESTCD" Name="Nervous System Test Code" DataType="text">
  <CodeListItem CodedValue="INTP" def:ExtendedValue="Yes"/>
  <CodeListItem CodedValue="STALE" ExtendedValue="Yes"/>
  <Alias Context="nci:ExtCodeID" Name="C22222"/>
</CodeList>
</MetaDataVersion></Study></ODM>"#;

/// SDTM 2024-09-27: `C22222` carries an exact `INTP`, a term whose
/// synonym splits to `alias`, and the combined
/// `"bacteria; bacteriophage"` — `C99999` repeats `INTP` but is a
/// different list.
const SDTM_2024: &str = r#"{
    "version": "2024-09-27",
    "codelists": [
        {
            "conceptId": "C22222",
            "submissionValue": "NVTESTCD",
            "extensible": "false",
            "terms": [
                {"conceptId": "C1", "submissionValue": "INTP"},
                {"conceptId": "C2", "submissionValue": "ALPHA", "synonyms": ["one ; alias"]},
                {"conceptId": "C3", "submissionValue": "bacteria; bacteriophage"}
            ]
        },
        {
            "conceptId": "C99999",
            "submissionValue": "OTHERLIST",
            "terms": [
                {"conceptId": "C9", "submissionValue": "INTP"}
            ]
        }
    ]
}"#;

fn parse_define(xml: &str) -> DefineMetadata {
    DefineMetadata::from_xml(xml, None, None, &Budget::default()).expect("the fixture parses")
}

fn package(package_id: &str, json: &str) -> Arc<CtMetadata> {
    Arc::new(
        CtMetadata::from_json(package_id, json, &Budget::default()).expect("the fixture parses"),
    )
}

fn sdtm_2024() -> Arc<CtMetadata> {
    package("sdtmct-2024-09-27", SDTM_2024)
}

#[test]
fn define_normalizes_item_ref_and_codelist_details() {
    let define = parse_define(V21);

    // The shared ItemDef carries per-`ItemRef` role/no-data state —
    // absent vs explicit `""` preserved — and the CodeListRef OID
    // survives a missing target.
    let ae = &define.datasets()[0];
    assert_eq!(ae.variables()[0].role(), Some("Result Qualifier"));
    assert_eq!(ae.variables()[0].has_no_data(), Some("Yes"));
    assert_eq!(ae.variables()[0].codelist_oid(), Some("CL.NVTESTCD"));
    assert_eq!(ae.variables()[1].role(), Some("Variable Qualifier"));
    assert_eq!(ae.variables()[1].has_no_data(), None);
    assert_eq!(ae.variables()[1].codelist_oid(), Some("CL.MISSING"));
    assert!(define.codelist("CL.MISSING").is_none());
    assert_eq!(ae.variables()[2].role(), None);
    assert_eq!(ae.variables()[2].has_no_data(), Some(""));
    assert_eq!(ae.variables()[2].codelist_oid(), None);
    let dm = &define.datasets()[1];
    assert_eq!(dm.variables()[0].role(), Some("Identifier"));
    assert_eq!(dm.variables()[0].has_no_data(), None);

    // The CodeList normalizes — decoy alias skipped, document order
    // and `def:ExtendedValue` kept, `CodedValue=""` retained.
    let codelists = define.codelists();
    assert_eq!(codelists.len(), 2);
    let list = define.codelist("CL.NVTESTCD").unwrap();
    assert_eq!(list.oid(), "CL.NVTESTCD");
    assert_eq!(list.name(), Some("Nervous System Test Code"));
    assert_eq!(list.ccode(), Some("C22222"));
    let extended: Vec<(&str, bool, Option<&str>)> = list
        .items()
        .iter()
        .map(|item| (item.coded_value(), item.is_extended(), item.ccode()))
        .collect();
    assert_eq!(
        extended,
        [
            ("INTP", true, Some("C11111")),
            ("ORD", false, None),
            ("alias", true, None),
            ("bacteriophage", true, None),
            ("MISSINGX", true, None),
            ("LOWER", false, None),
            ("OTHER", false, None),
            ("", true, None),
        ]
    );

    // The ExternalCodeList-only `CodeList` keeps parsing without a
    // `Name` and still feeds the dictionary-version read.
    let external = &codelists[1];
    assert_eq!(external.name(), None);
    assert_eq!(external.ccode(), None);
    assert!(external.items().is_empty());
    assert_eq!(
        define.external_dictionary_version(ExternalDictionaryType::Loinc),
        Some("2.70")
    );
}

#[test]
fn define_20_extension_uses_its_own_namespace() {
    let define = parse_define(V20_EXT);
    let list = define.codelist("CL.NVTESTCD").unwrap();
    let flags: Vec<bool> = list.items().iter().map(|item| item.is_extended()).collect();
    assert_eq!(flags, [true, false]);
    let package = sdtm_2024();
    let result =
        define_extended_terms_in_ct(&define, &[package.as_ref()], true, &Budget::default())
            .unwrap();
    assert_eq!(result.values(), ["Nervous System Test Code (C22222): INTP"]);
}

#[test]
fn duplicate_codelist_oid_rejects() {
    let xml = V21.replace(
        "<CodeList OID=\"CL.EXT\">",
        "<CodeList OID=\"CL.NVTESTCD\">",
    );
    let error = DefineMetadata::from_xml(xml.as_str(), None, None, &Budget::default()).unwrap_err();
    assert!(error.reason().contains("duplicate CodeList OID"));

    // The failed parse releases every reservation it took.
    let budget = Budget::default();
    assert!(DefineMetadata::from_xml(xml.as_str(), None, None, &budget).is_err());
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn extension_terms_match_their_ct_list() {
    let define = parse_define(V21);
    let package = sdtm_2024();
    let result =
        define_extended_terms_in_ct(&define, &[package.as_ref()], true, &Budget::default())
            .unwrap();
    assert_eq!(
        result.values(),
        [
            "Nervous System Test Code (C22222): INTP",
            "Nervous System Test Code (C22222): alias",
            "Nervous System Test Code (C22222): bacteriophage",
        ]
    );

    // Case-insensitive matching folds the extension spelling — the
    // result set is unchanged because every decoy flag stays false.
    let insensitive =
        define_extended_terms_in_ct(&define, &[package.as_ref()], false, &Budget::default())
            .unwrap();
    assert_eq!(insensitive.values(), result.values());

    // No package yields nothing; explicit empty selection is
    // respected.
    let empty = define_extended_terms_in_ct(&define, &[], true, &Budget::default()).unwrap();
    assert!(empty.values().is_empty());
}

#[test]
fn extension_case_toggle_matches_folded_terms() {
    // An extension spelled `intp` needs case-insensitive matching to
    // hit the `INTP` term.
    let xml = V21.replace(
        r#"<EnumeratedItem CodedValue="MISSINGX" OrderNumber="5" def:ExtendedValue="Yes"/>"#,
        r#"<EnumeratedItem CodedValue="intp" OrderNumber="5" def:ExtendedValue="Yes"/>"#,
    );
    let define = parse_define(xml.as_str());
    let package = sdtm_2024();
    let strict =
        define_extended_terms_in_ct(&define, &[package.as_ref()], true, &Budget::default())
            .unwrap();
    assert_eq!(
        strict.values(),
        [
            "Nervous System Test Code (C22222): INTP",
            "Nervous System Test Code (C22222): alias",
            "Nervous System Test Code (C22222): bacteriophage",
        ]
    );
    let folded =
        define_extended_terms_in_ct(&define, &[package.as_ref()], false, &Budget::default())
            .unwrap();
    assert_eq!(
        folded.values(),
        [
            "Nervous System Test Code (C22222): INTP",
            "Nervous System Test Code (C22222): alias",
            "Nervous System Test Code (C22222): bacteriophage",
            "Nervous System Test Code (C22222): intp",
        ]
    );
}

#[test]
fn extension_requires_whole_combined_subparts() {
    // `"bacter"` and `"bacteria; OTHER"` are not whole trimmed
    // subparts of `"bacteria; bacteriophage"` — neither emits.
    let xml = V21.replace(
        r#"<EnumeratedItem CodedValue="MISSINGX" OrderNumber="5" def:ExtendedValue="Yes"/>"#,
        r#"<EnumeratedItem CodedValue="bacter" OrderNumber="5" def:ExtendedValue="Yes"/>
  <EnumeratedItem CodedValue="bacteria; OTHER" OrderNumber="9" def:ExtendedValue="Yes"/>"#,
    );
    let define = parse_define(xml.as_str());
    let package = sdtm_2024();
    let result =
        define_extended_terms_in_ct(&define, &[package.as_ref()], true, &Budget::default())
            .unwrap();
    assert_eq!(
        result.values(),
        [
            "Nervous System Test Code (C22222): INTP",
            "Nervous System Test Code (C22222): alias",
            "Nervous System Test Code (C22222): bacteriophage",
        ]
    );

    // The full combined spelling does match — whole-subpart on both
    // sides.
    let xml = xml.replace(
        r#"<EnumeratedItem CodedValue="bacter" OrderNumber="5" def:ExtendedValue="Yes"/>"#,
        r#"<EnumeratedItem CodedValue="bacteria; bacteriophage" OrderNumber="5" def:ExtendedValue="Yes"/>"#,
    );
    let combined = parse_define(xml.as_str());
    let result =
        define_extended_terms_in_ct(&combined, &[package.as_ref()], true, &Budget::default())
            .unwrap();
    assert!(
        result
            .values()
            .contains(&"Nervous System Test Code (C22222): bacteria; bacteriophage".to_string())
    );
}

#[test]
fn budget_failure_leaves_no_leak() {
    let define = parse_define(V21);
    let package = sdtm_2024();
    let budget = Budget::new(Some(0), Some(0));
    assert!(matches!(
        define_extended_terms_in_ct(&define, &[package.as_ref()], true, &budget),
        Err(core_rs::EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn define_extensible_codelists_reads_define_without_ct() {
    let define = parse_define(V21);
    let expected = ["INTP", "alias", "bacteriophage", "MISSINGX", ""];
    // A case-folded named lookup keeps declaration order and retains
    // even the explicit empty coded value; no CT package is involved.
    let result = define_extensible_codelists(
        &define,
        &["nervous system test code".to_string()],
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(result.values(), expected);
    // A repeated request repeats the list's values.
    let repeated = define_extensible_codelists(
        &define,
        &[
            "Nervous System Test Code".to_string(),
            "nervous system test code".to_string(),
        ],
        &Budget::default(),
    )
    .unwrap();
    let mut duplicated = expected.to_vec();
    duplicated.extend(expected);
    assert_eq!(repeated.values(), duplicated);
    // The sole exact `ALL` request walks the same eligible list in
    // document order.
    let all =
        define_extensible_codelists(&define, &["ALL".to_string()], &Budget::default()).unwrap();
    assert_eq!(all.values(), expected);
    // `All` is only a codelist-name lookup, not the ALL selector.
    assert!(matches!(
        define_extensible_codelists(&define, &["All".to_string()], &Budget::default()),
        Err(core_rs::EvaluationError::MissingReference { .. })
    ));
}

#[test]
fn define_extensible_codelists_selects_only_named_nci_coded_lists() {
    let xml = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1">
<ItemGroupDef OID="IG.AE" Name="AE"/>
<CodeList OID="CL.ONE" Name="One" DataType="text">
  <EnumeratedItem CodedValue="x1" def:ExtendedValue="Yes"/>
  <EnumeratedItem CodedValue="x1" def:ExtendedValue="Yes"/>
  <EnumeratedItem CodedValue="plain"/>
  <Alias Context="nci:ExtCodeID" Name="C1"/>
</CodeList>
<CodeList OID="CL.TWO" Name="Two" DataType="text">
  <EnumeratedItem CodedValue="x2" def:ExtendedValue="Yes"/>
  <Alias Context="nci:ExtCodeID" Name="C2"/>
</CodeList>
<CodeList OID="CL.NOALIAS" Name="NoAlias" DataType="text">
  <EnumeratedItem CodedValue="skip" def:ExtendedValue="Yes"/>
</CodeList>
<CodeList OID="CL.NONAME" DataType="text">
  <EnumeratedItem CodedValue="skip" def:ExtendedValue="Yes"/>
  <Alias Context="nci:ExtCodeID" Name="C3"/>
</CodeList>
<CodeList OID="CL.EMPTY" Name="Empty" DataType="text">
  <EnumeratedItem CodedValue="plain"/>
  <Alias Context="nci:ExtCodeID" Name="C4"/>
</CodeList>
</MetaDataVersion></Study></ODM>"#;
    let define = parse_define(xml);
    // Declaration order across lists, duplicate values preserved.
    let all =
        define_extensible_codelists(&define, &["ALL".to_string()], &Budget::default()).unwrap();
    assert_eq!(all.values(), ["x1", "x1", "x2"]);
    let named = define_extensible_codelists(
        &define,
        &["two".to_string(), "ONE".to_string()],
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(named.values(), ["x2", "x1", "x1"]);
    // A matched list without extended terms is still a missing
    // reference; unnamed/unaliased lists are not candidates.
    for name in ["Empty", "NoAlias"] {
        assert!(matches!(
            define_extensible_codelists(&define, &[name.to_string()], &Budget::default()),
            Err(core_rs::EvaluationError::MissingReference { .. })
        ));
    }
}

#[test]
fn define_extensible_codelists_rejects_bad_requests_and_ambiguity() {
    let define = parse_define(V21);
    assert!(matches!(
        define_extensible_codelists(&define, &[], &Budget::default()),
        Err(core_rs::EvaluationError::InvalidDefinition { .. })
    ));
    assert!(matches!(
        define_extensible_codelists(
            &define,
            &["ALL".to_string(), "Nervous System Test Code".to_string()],
            &Budget::default(),
        ),
        Err(core_rs::EvaluationError::InvalidDefinition { .. })
    ));
    // Two eligible lists whose names differ only in ASCII case make
    // the folded named lookup unresolved, while ALL still succeeds.
    let duplicated = V21.replace(
        "<CodeList OID=\"CL.EXT\">",
        "<CodeList OID=\"CL.CASE\" Name=\"NERVOUS SYSTEM TEST CODE\">\n  <EnumeratedItem CodedValue=\"CASE\" def:ExtendedValue=\"Yes\"/>\n  <Alias Context=\"nci:ExtCodeID\" Name=\"C33333\"/>\n</CodeList>\n<CodeList OID=\"CL.EXT\">",
    );
    let define = parse_define(&duplicated);
    assert!(matches!(
        define_extensible_codelists(
            &define,
            &["nervous system test code".to_string()],
            &Budget::default(),
        ),
        Err(core_rs::EvaluationError::UnresolvedReference { .. })
    ));
    let all =
        define_extensible_codelists(&define, &["ALL".to_string()], &Budget::default()).unwrap();
    assert!(all.values().contains(&"CASE".to_string()));
}

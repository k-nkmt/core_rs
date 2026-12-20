use super::*;
use crate::core::error::CapacityResource;
use crate::reference::define_xml::DatasetResolution;
use arrow_array::{ArrayRef, Decimal128Array, Float32Array, Float64Array, Int64Array, StringArray};
use std::collections::HashMap;
use std::sync::Arc;

/// The unit fixture: `RSCAT` selects `VL.RSCAT` — three items:
/// `CC` (codelist C118971, first where clause `WC.CC`, plus a
/// dangling second `def:WhereClauseRef` the resolution must
/// never read), `NOCL` (no `CodeListRef`), and `NOALIAS` (a
/// codelist without an `nci:ExtCodeID` alias). `RSORRES` selects
/// the malformed, unrelated `VL.DECOY`.
const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.RS" Name="RS">
        <ItemRef ItemOID="IT.RS.RSCAT"/>
        <ItemRef ItemOID="IT.RS.RSTESTCD"/>
        <ItemRef ItemOID="IT.RS.RSSEQ"/>
        <ItemRef ItemOID="IT.RS.RSFLOAT"/>
        <ItemRef ItemOID="IT.RS.RSBOOL"/>
        <ItemRef ItemOID="IT.RS.RSEVAL"/>
        <ItemRef ItemOID="IT.RS.RSORRES"/>
      </ItemGroupDef>
      <ItemDef OID="IT.RS.RSCAT" Name="RSCAT">
        <def:ValueListRef ValueListOID="VL.RSCAT"/>
      </ItemDef>
      <ItemDef OID="IT.RS.RSTESTCD" Name="RSTESTCD"/>
      <ItemDef OID="IT.RS.RSSEQ" Name="RSSEQ"/>
      <ItemDef OID="IT.RS.RSFLOAT" Name="RSFLOAT"/>
      <ItemDef OID="IT.RS.RSBOOL" Name="RSBOOL"/>
      <ItemDef OID="IT.RS.RSEVAL" Name="RSEVAL"/>
      <ItemDef OID="IT.RS.RSCAT.CC" Name="RSCAT">
        <CodeListRef CodeListOID="CL.CCAT"/>
      </ItemDef>
      <ItemDef OID="IT.RS.RSCAT.NOCL" Name="RSCAT"/>
      <ItemDef OID="IT.RS.RSCAT.NOALIAS" Name="RSCAT">
        <CodeListRef CodeListOID="CL.NOALIAS"/>
      </ItemDef>
      <ItemDef OID="IT.RS.RSORRES" Name="RSORRES">
        <def:ValueListRef ValueListOID="VL.DECOY"/>
      </ItemDef>
      <CodeList OID="CL.CCAT" Name="CC">
        <Alias Context="nci:ExtCodeID" Name="C118971"/>
      </CodeList>
      <CodeList OID="CL.NOALIAS" Name="NA">
        <Alias Context="vendor" Name="C000000"/>
      </CodeList>
      <def:ValueListDef OID="VL.RSCAT">
        <ItemRef ItemOID="IT.RS.RSCAT.CC">
          <def:WhereClauseRef WhereClauseOID="WC.CC"/>
          <def:WhereClauseRef WhereClauseOID="WC.GONE.IGNORED"/>
        </ItemRef>
        <ItemRef ItemOID="IT.RS.RSCAT.NOCL">
          <def:WhereClauseRef WhereClauseOID="WC.IN"/>
        </ItemRef>
        <ItemRef ItemOID="IT.RS.RSCAT.NOALIAS">
          <def:WhereClauseRef WhereClauseOID="WC.IN"/>
        </ItemRef>
      </def:ValueListDef>
      <def:ValueListDef OID="VL.DECOY">
        <ItemRef ItemOID="IT.RS.MISSING">
          <def:WhereClauseRef WhereClauseOID="WC.GONE"/>
        </ItemRef>
      </def:ValueListDef>
      <def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSCAT">
          <CheckValue>CC-CLASS</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>
      <def:WhereClauseDef OID="WC.IN">
        <RangeCheck Comparator="IN" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>TOKENA</CheckValue>
          <CheckValue>TOKENB</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>
    </MetaDataVersion>
  </Study>
</ODM>
"#;

fn parse_define(xml: &str) -> DefineMetadata {
    DefineMetadata::from_xml(xml, None, None, &Budget::default()).expect("the fixture parses")
}

fn dataset(define: &DefineMetadata) -> &DefineDataset {
    match define.resolve_dataset("RS", None) {
        DatasetResolution::Unique(dataset) => dataset,
        _ => panic!("the fixture resolves RS uniquely"),
    }
}

fn base_define() -> DefineMetadata {
    parse_define(XML)
}

/// Mutates the base fixture — the `from` text must be present so
/// a drifting fixture never silently skips the case.
fn mutated(from: &str, to: &str) -> String {
    let xml = XML.replacen(from, to, 1);
    assert_ne!(xml, XML, "the mutation must apply");
    xml
}

fn table_metadata(columns: &[(&str, DataType)]) -> TableMetadata {
    TableMetadata {
        name_to_index: columns
            .iter()
            .enumerate()
            .map(|(index, (name, _))| (name.to_string(), index))
            .collect::<HashMap<_, _>>(),
        field_types: columns.iter().map(|(_, ty)| ty.clone()).collect(),
    }
}

fn text_table() -> TableMetadata {
    table_metadata(&[
        ("RSCAT", DataType::Utf8),
        ("RSTESTCD", DataType::Utf8),
        ("RSEVAL", DataType::Utf8),
    ])
}

fn bind<'a>(define: &'a DefineMetadata, variable: &str) -> ValueListBinding<'a> {
    bind_value_list(define, dataset(define), variable, &Budget::default())
        .expect("the fixture binding succeeds")
}

fn bound(binding: ValueListBinding<'_>) -> BoundItems<'_> {
    match binding {
        ValueListBinding::Bound(bound) => bound,
        ValueListBinding::Skip { code, .. } => panic!("expected bound items, got skip {code}"),
    }
}

fn bind_error(define: &DefineMetadata, variable: &str) -> VlmBindingError {
    match bind_value_list(define, dataset(define), variable, &Budget::default()) {
        Err(error) => error,
        Ok(ValueListBinding::Bound(_)) => panic!("expected a binding failure, got bound items"),
        Ok(ValueListBinding::Skip { code, .. }) => {
            panic!("expected a binding failure, got skip {code}")
        }
    }
}

fn missing_reference(error: VlmBindingError) -> String {
    match error {
        VlmBindingError::MissingReference(message) => message,
        other => panic!("expected missing_reference, got {other:?}"),
    }
}

/// Prepares the fixture binding against `table` — the exact
/// destructure the driving runtime performs.
fn prepare<'a>(
    binding: ValueListBinding<'a>,
    table: &TableMetadata,
) -> Result<PreparedItems<'a>, VlmBindingError> {
    let bound = bound(binding);
    prepare_items(bound.items, bound.range_count, table, &Budget::default())
}

fn text_column(values: &[Option<&str>]) -> ArrayRef {
    Arc::new(StringArray::from(values.to_vec()))
}

/// The parser keeps only the first `def:WhereClauseRef` of an
/// `ItemRef`: the dangling second reference is never read, so
/// the item binds cleanly even though `WC.GONE.IGNORED` names no
/// declared `WhereClauseDef`.
#[test]
fn first_where_clause_ref_binds_and_a_dangling_second_is_never_read() {
    let define = base_define();
    let items = define
        .value_list("VL.RSCAT")
        .expect("the value list parses");
    assert_eq!(items[0].where_clause_oid.as_deref(), Some("WC.CC"));
    assert!(define.where_clause("WC.GONE.IGNORED").is_none());
    let bound = bound(bind(&define, "RSCAT"));
    assert_eq!(bound.items.len(), 3);
}

/// Only the selected variable's value list is read: the
/// unrelated `VL.DECOY` is malformed — a dangling item and a
/// dangling where clause — yet the selected binding succeeds;
/// selecting the decoy's own variable does diagnose it.
#[test]
fn unrelated_malformed_value_lists_are_never_diagnosed() {
    let define = base_define();
    assert!(define.value_list("VL.DECOY").is_some());
    let bound = bound(bind(&define, "RSCAT"));
    assert_eq!(bound.items.len(), 3);
    let error = bind_error(&define, "RSORRES");
    assert_eq!(
        missing_reference(error),
        "VLM item IT.RS.MISSING of ValueListDef VL.DECOY names no declared ItemDef"
    );
}

/// The same `ItemOID` declared twice binds once per declaration —
/// the fan-out lanes are never deduplicated.
#[test]
fn duplicate_item_refs_bind_once_per_declaration() {
    let item = r#"<ItemRef ItemOID="IT.RS.RSCAT.CC">
          <def:WhereClauseRef WhereClauseOID="WC.CC"/>
          <def:WhereClauseRef WhereClauseOID="WC.GONE.IGNORED"/>
        </ItemRef>"#;
    let xml = mutated(item, &format!("{item}\n        {item}"));
    let define = parse_define(&xml);
    let bound = bound(bind(&define, "RSCAT"));
    assert_eq!(bound.items.len(), 4);
    assert_eq!(bound.items[0].ccode, Some("C118971"));
    assert_eq!(bound.items[1].ccode, Some("C118971"));
}

/// An item without a `CodeListRef` — or whose codelist carries
/// no `nci:ExtCodeID` alias — binds a null `ccode`.
#[test]
fn items_bind_null_ccode_without_a_codelist_ref_or_nci_alias() {
    let define = base_define();
    let bound = bound(bind(&define, "RSCAT"));
    assert_eq!(bound.items[0].ccode, Some("C118971"));
    assert_eq!(bound.items[1].ccode, None);
    assert_eq!(bound.items[2].ccode, None);
}

/// The skip resolutions carry their exact codes and messages; a
/// dangling `ValueListRef` is a reference failure, not a skip.
#[test]
fn selected_variable_resolution_skips_and_dangling_list() {
    let define = base_define();
    match bind(&define, "XXCAT") {
        ValueListBinding::Skip { code, message } => {
            assert_eq!(code, "vlm_variable_not_declared");
            assert_eq!(
                message,
                "variable XXCAT is not declared in ItemGroupDef IG.RS"
            );
        }
        _ => panic!("an undeclared variable skips"),
    }
    match bind(&define, "RSTESTCD") {
        ValueListBinding::Skip { code, message } => {
            assert_eq!(code, "vlm_no_value_list");
            assert_eq!(
                message,
                "variable RSTESTCD in ItemGroupDef IG.RS declares no def:ValueListRef"
            );
        }
        _ => panic!("a variable without a value list skips"),
    }
    let xml = mutated(r#"ValueListOID="VL.RSCAT""#, r#"ValueListOID="VL.GONE""#);
    let define = parse_define(&xml);
    let error = bind_error(&define, "RSCAT");
    assert_eq!(
        missing_reference(error),
        "variable IT.RS.RSCAT in ItemGroupDef IG.RS references undeclared ValueListDef VL.GONE"
    );
}

/// Every malformed reference shape reports its exact message
/// before any schema or row concern; comparator spellings are
/// case-sensitive and only `EQ`/`IN` are adopted.
#[test]
fn reference_diagnostics_pin_exact_messages() {
    let cases: Vec<(String, &str)> = vec![
        // An `ItemRef` without an `ItemOID`.
        (
            mutated(r#"<ItemRef ItemOID="IT.RS.RSCAT.CC">"#, r#"<ItemRef>"#),
            "ValueListDef VL.RSCAT declares an ItemRef with no ItemOID",
        ),
        // An `ItemRef` naming no declared `ItemDef`.
        (
            mutated(
                r#"<ItemRef ItemOID="IT.RS.RSCAT.CC">"#,
                r#"<ItemRef ItemOID="IT.RS.NOPE">"#,
            ),
            "VLM item IT.RS.NOPE of ValueListDef VL.RSCAT names no declared ItemDef",
        ),
        // An item without a `def:WhereClauseRef`.
        (
            mutated(
                r#"<def:WhereClauseRef WhereClauseOID="WC.CC"/>
          <def:WhereClauseRef WhereClauseOID="WC.GONE.IGNORED"/>"#,
                r#""#,
            ),
            "VLM item IT.RS.RSCAT.CC declares no def:WhereClauseRef",
        ),
        // A dangling `WhereClauseOID`.
        (
            mutated(r#"WhereClauseOID="WC.CC""#, r#"WhereClauseOID="WC.GONE""#),
            "VLM item IT.RS.RSCAT.CC references undeclared WhereClauseDef WC.GONE",
        ),
        // A `WhereClauseDef` without a `RangeCheck`.
        (
            {
                let clause = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSCAT">
          <CheckValue>CC-CLASS</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
                mutated(clause, r#"<def:WhereClauseDef OID="WC.CC"/>"#)
            },
            "WhereClauseDef WC.CC declares no RangeCheck",
        ),
        // A `RangeCheck` without an ItemOID attribute.
        (
            mutated(
                r#"<RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">"#,
                r#"<RangeCheck Comparator="EQ">"#,
            ),
            "a RangeCheck in WhereClauseDef WC.CC carries no def:ItemOID",
        ),
        // A `RangeCheck` naming no declared `ItemDef`.
        (
            mutated(
                r#"def:ItemOID="IT.RS.RSTESTCD""#,
                r#"def:ItemOID="IT.RS.NOPE""#,
            ),
            "RangeCheck def:ItemOID IT.RS.NOPE names no declared ItemDef",
        ),
        // A `RangeCheck` without a `CheckValue`.
        (
            mutated(
                r#"<RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>"#,
                r#"<RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD"/>"#,
            ),
            "a RangeCheck on column RSTESTCD in WhereClauseDef WC.CC declares no CheckValue",
        ),
        // A `RangeCheck` without a `Comparator`.
        (
            mutated(
                r#"<RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">"#,
                r#"<RangeCheck def:ItemOID="IT.RS.RSTESTCD">"#,
            ),
            "a RangeCheck on column RSTESTCD in WhereClauseDef WC.CC carries no Comparator",
        ),
        // A dangling `CodeListRef`.
        (
            mutated(r#"CodeListOID="CL.CCAT""#, r#"CodeListOID="CL.GONE""#),
            "VLM item IT.RS.RSCAT.CC CodeListRef CL.GONE names no declared CodeList",
        ),
    ];
    for (xml, expected) in cases {
        let define = parse_define(&xml);
        let error = bind_error(&define, "RSCAT");
        assert_eq!(missing_reference(error), expected);
    }

    // Unsupported comparator spellings — `NE` and the lowercase
    // `eq` — are `Unsupported`, never `Incomplete`.
    for comparator in ["NE", "eq"] {
        let xml = mutated(
            r#"<RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">"#,
            &format!(r#"<RangeCheck Comparator="{comparator}" def:ItemOID="IT.RS.RSTESTCD">"#),
        );
        let define = parse_define(&xml);
        match bind_error(&define, "RSCAT") {
            VlmBindingError::UnsupportedComparator(message) => assert_eq!(
                message,
                format!(
                    "a RangeCheck on column RSTESTCD in WhereClauseDef WC.CC uses unsupported Comparator {comparator:?}"
                )
            ),
            other => panic!("expected unsupported_vlm_comparator, got {other:?}"),
        }
    }
}

/// Items diagnose in declaration order: the first item's
/// comparator failure precedes the second item's dangling
/// `ItemOID`.
#[test]
fn reference_failures_diagnose_in_declaration_order() {
    let xml = mutated(
        r#"<RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">"#,
        r#"<RangeCheck Comparator="NE" def:ItemOID="IT.RS.RSTESTCD">"#,
    );
    let xml = xml.replacen(
        r#"<ItemRef ItemOID="IT.RS.RSCAT.NOCL">"#,
        r#"<ItemRef ItemOID="IT.RS.NOPE">"#,
        1,
    );
    let define = parse_define(&xml);
    match bind_error(&define, "RSCAT") {
        VlmBindingError::UnsupportedComparator(message) => {
            assert!(message.contains("Comparator \"NE\""), "{message}")
        }
        other => panic!("the first item's failure wins, got {other:?}"),
    }
}

/// `EQ` consumes the first `CheckValue` only — the prepared text
/// values hold one entry, a row equal to the second token is
/// outside the range, and text compares case-sensitively. `IN`
/// consumes and matches any.
#[test]
fn eq_consumes_only_the_first_check_value() {
    let xml = mutated(
        r#"<RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>"#,
        r#"<RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
          <CheckValue>ONLYSECOND</CheckValue>
        </RangeCheck>"#,
    );
    let define = parse_define(&xml);
    let table = text_table();
    let prepared = prepare(bind(&define, "RSCAT"), &table).expect("the ranges prepare");
    let range = &prepared.items[0].ranges[0];
    let PreparedValues::Text(values) = &range.values else {
        panic!("a text column keeps verbatim values");
    };
    assert_eq!(values.len(), 1, "EQ consumes the first CheckValue only");

    let column = text_column(&[Some("HAMD101"), Some("ONLYSECOND"), Some("hamd101"), None]);
    assert!(range_matches(range, &column, 0).unwrap());
    assert!(!range_matches(range, &column, 1).unwrap());
    assert!(
        !range_matches(range, &column, 2).unwrap(),
        "text compares case-sensitively"
    );
    assert!(
        !range_matches(range, &column, 3).unwrap(),
        "a non-blank value never matches a missing cell"
    );

    // `IN` consumes every value and matches any of them.
    let define = base_define();
    let prepared = prepare(bind(&define, "RSCAT"), &table).expect("the ranges prepare");
    let range = &prepared.items[1].ranges[0];
    let PreparedValues::Text(values) = &range.values else {
        panic!("a text column keeps verbatim values");
    };
    assert_eq!(values.len(), 2, "IN consumes every CheckValue");
    let column = text_column(&[Some("TOKENA"), Some("TOKENB"), Some("TOKENC")]);
    assert!(range_matches(range, &column, 0).unwrap());
    assert!(range_matches(range, &column, 1).unwrap());
    assert!(!range_matches(range, &column, 2).unwrap());
}

/// Malformed secondary `EQ` values are never parsed — the
/// numeric binding succeeds; the same values under `IN` are all
/// parsed and the failure reports the exact message.
#[test]
fn malformed_values_after_the_first_eq_value_are_never_parsed() {
    let numeric = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSSEQ">
          <CheckValue>1</CheckValue>
          <CheckValue>junk</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    let clause = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSCAT">
          <CheckValue>CC-CLASS</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    let table = table_metadata(&[
        ("RSSEQ", DataType::Int64),
        ("RSCAT", DataType::Utf8),
        ("RSTESTCD", DataType::Utf8),
    ]);

    let xml = mutated(clause, numeric);
    let define = parse_define(&xml);
    let prepared = prepare(bind(&define, "RSCAT"), &table)
        .expect("EQ never parses the malformed secondary value");
    let range = &prepared.items[0].ranges[0];
    let PreparedValues::Int(values) = &range.values else {
        panic!("an Int64 column parses integer values");
    };
    assert_eq!(values.len(), 1);
    assert_eq!(values[0], Some(1));

    let xml = mutated(
        clause,
        &numeric.replace(r#"Comparator="EQ""#, r#"Comparator="IN""#),
    );
    let define = parse_define(&xml);
    match prepare(bind(&define, "RSCAT"), &table) {
        Err(VlmBindingError::InvalidRangeValue(message)) => assert_eq!(
            message,
            r#"CheckValue "junk" does not parse as an integer for Int64 column RSSEQ"#
        ),
        other => panic!("IN parses every value, got {}", result_len(&other)),
    }
}

fn result_len(result: &Result<PreparedItems<'_>, VlmBindingError>) -> String {
    match result {
        Ok(_) => "prepared items".to_string(),
        Err(error) => format!("{error:?}"),
    }
}

/// A blank `CheckValue` parses to the missing-cell marker: text
/// matches a missing cell — and, because the scan never folds
/// empty strings, an empty text cell as well; numeric blanks are
/// `None` and match only missing cells.
#[test]
fn blank_check_values_match_missing_cells() {
    let blank = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue></CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    let clause = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSCAT">
          <CheckValue>CC-CLASS</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    let xml = mutated(clause, blank);
    let define = parse_define(&xml);
    let table = text_table();
    let prepared = prepare(bind(&define, "RSCAT"), &table).expect("the ranges prepare");
    let range = &prepared.items[0].ranges[0];
    let column = text_column(&[None, Some(""), Some("x")]);
    assert!(
        range_matches(range, &column, 0).unwrap(),
        "a blank value matches a missing cell"
    );
    assert!(
        range_matches(range, &column, 1).unwrap(),
        "a blank value also equals an empty text cell"
    );
    assert!(!range_matches(range, &column, 2).unwrap());

    // Numeric blanks are `None` — they match a missing cell and
    // never a present number.
    let numeric = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="IN" def:ItemOID="IT.RS.RSSEQ">
          <CheckValue></CheckValue>
          <CheckValue>7</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    let xml = mutated(clause, numeric);
    let define = parse_define(&xml);
    let table = table_metadata(&[
        ("RSSEQ", DataType::Int64),
        ("RSCAT", DataType::Utf8),
        ("RSTESTCD", DataType::Utf8),
    ]);
    let prepared = prepare(bind(&define, "RSCAT"), &table).expect("the ranges prepare");
    let range = &prepared.items[0].ranges[0];
    let PreparedValues::Int(values) = &range.values else {
        panic!("an Int64 column parses integer values");
    };
    assert_eq!(values.len(), 2);
    assert_eq!(values[0], None);
    assert_eq!(values[1], Some(7));
    let column: ArrayRef = Arc::new(Int64Array::from(vec![None, Some(5), Some(7)]));
    assert!(range_matches(range, &column, 0).unwrap());
    assert!(!range_matches(range, &column, 1).unwrap());
    assert!(range_matches(range, &column, 2).unwrap());
}

/// `Float64` values normalize to `+0.0` bits exactly like the
/// cell read: `-0` and `0` spellings and signs cross-match.
#[test]
fn float_zero_signs_normalize() {
    let clause = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSCAT">
          <CheckValue>CC-CLASS</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    let float = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="IN" def:ItemOID="IT.RS.RSFLOAT">
          <CheckValue>-0</CheckValue>
          <CheckValue>1.5</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    let xml = mutated(clause, float);
    let define = parse_define(&xml);
    let table = table_metadata(&[
        ("RSFLOAT", DataType::Float64),
        ("RSCAT", DataType::Utf8),
        ("RSTESTCD", DataType::Utf8),
    ]);
    let prepared = prepare(bind(&define, "RSCAT"), &table).expect("the ranges prepare");
    let range = &prepared.items[0].ranges[0];
    let PreparedValues::Float(values) = &range.values else {
        panic!("a Float64 column parses float values");
    };
    assert_eq!(values.len(), 2);
    assert_eq!(values[0], Some(0.0f64.to_bits()));
    assert_eq!(values[1], Some(1.5f64.to_bits()));
    let column: ArrayRef = Arc::new(Float64Array::from(vec![
        Some(0.0),
        Some(-0.0),
        Some(1.5),
        Some(-1.5),
        None,
    ]));
    assert!(
        range_matches(range, &column, 0).unwrap(),
        "+0.0 matches the -0 spelling"
    );
    assert!(
        range_matches(range, &column, 1).unwrap(),
        "-0.0 matches the -0 spelling — both normalize to +0.0 bits"
    );
    assert!(range_matches(range, &column, 2).unwrap());
    assert!(!range_matches(range, &column, 3).unwrap());
    assert!(
        !range_matches(range, &column, 4).unwrap(),
        "a non-blank value never matches a missing cell"
    );
}

/// A where-clause column whose declared type a `RangeCheck`
/// cannot compare fails the schema binding — before any row is
/// read — with the exact message; a column the schema lacks is
/// `unknown_column` with its own distinct message.
#[test]
fn schema_binding_diagnoses_type_and_absence_before_scanning() {
    let numeric = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSSEQ">
          <CheckValue>1</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    let clause = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSCAT">
          <CheckValue>CC-CLASS</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    let xml = mutated(clause, numeric);
    let define = parse_define(&xml);
    let table = table_metadata(&[
        ("RSSEQ", DataType::Boolean),
        ("RSCAT", DataType::Utf8),
        ("RSTESTCD", DataType::Utf8),
    ]);
    match prepare(bind(&define, "RSCAT"), &table) {
        Err(VlmBindingError::InvalidRangeValue(message)) => assert_eq!(
            message,
            "where clause column RSSEQ declares Boolean, which a RangeCheck cannot compare"
        ),
        other => panic!(
            "expected invalid_vlm_range_value, got {}",
            result_len(&other)
        ),
    }

    let define = base_define();
    let table = table_metadata(&[("RSCAT", DataType::Utf8), ("RSEVAL", DataType::Utf8)]);
    match prepare(bind(&define, "RSCAT"), &table) {
        Err(VlmBindingError::UnknownColumn(message)) => assert_eq!(
            message,
            "where clause column RSTESTCD is not a column of the submitted table"
        ),
        other => panic!("expected unknown_column, got {}", result_len(&other)),
    }
}

/// Sibling names expand `--` against the domain, dedupe in
/// first-use order across the check leaves and the outputs, and
/// skip non-`Plain`/`Prefixed` output names entirely — the fixed
/// projection names need no schema column. A missing check-reading
/// sibling is returned separately rather than projected, an
/// output-only missing sibling is `unknown_column` with the exact
/// shared message, and a `Prefixed` name without a domain stays
/// unexpanded and therefore strict.
#[test]
fn siblings_expand_dedupe_and_validate() {
    let table = table_metadata(&[
        ("STUDYID", DataType::Utf8),
        ("RSCAT", DataType::Utf8),
        ("RSTESTCD", DataType::Utf8),
        ("RSEVAL", DataType::Utf8),
    ]);
    let outputs = vec![
        "RSEVAL".to_string(),
        "row_number".to_string(),
        "define_vlm_ccode".to_string(),
        "RSTESTCD".to_string(),
    ];
    let siblings = bind_siblings(
        ["RSEVAL", "--TESTCD"].into_iter(),
        &outputs,
        Some("RS"),
        &table,
        &Budget::default(),
    )
    .expect("the siblings resolve");
    assert_eq!(
        siblings.names,
        vec!["RSEVAL".to_string(), "RSTESTCD".to_string()]
    );
    assert_eq!(siblings.indices, vec![3, 2]);
    assert!(siblings.absent_check.is_empty());

    // A missing check-reading sibling is not projected, even when
    // the same name is also an output. Output resolution receives
    // the expanded absent name separately.
    let siblings = bind_siblings(
        ["RSEVAL", "RSGONE"].into_iter(),
        &["RSGONE".to_string()],
        Some("RS"),
        &table,
        &Budget::default(),
    )
    .expect("a missing check input is not an unknown column");
    assert_eq!(siblings.names, vec!["RSEVAL".to_string()]);
    assert_eq!(siblings.indices, vec![3]);
    assert_eq!(siblings.absent_check, vec!["RSGONE".to_string()]);

    // A prefixed check input expands before classification: the
    // expanded missing physical name is the row-reading absence.
    let siblings = bind_siblings(
        ["--GONE"].into_iter(),
        &["RSGONE".to_string()],
        Some("RS"),
        &table,
        &Budget::default(),
    )
    .expect("a missing prefixed check input is not an unknown column");
    assert!(siblings.names.is_empty());
    assert!(siblings.indices.is_empty());
    assert_eq!(siblings.absent_check, vec!["RSGONE".to_string()]);

    // Outputs alone are validated too — a `Plain` output the
    // schema lacks is the same `unknown_column`.
    match bind_siblings(
        std::iter::empty(),
        &["RSNOPE".to_string()],
        Some("RS"),
        &table,
        &Budget::default(),
    ) {
        Err(VlmBindingError::UnknownColumn(message)) => assert_eq!(
            message,
            "where clause or output column RSNOPE is not a column of the submitted table"
        ),
        Err(other) => panic!("expected unknown_column, got {other:?}"),
        Ok(_) => panic!("a missing output column diagnoses"),
    }

    // A `Prefixed` name without a domain never expands — it
    // diagnoses verbatim.
    match bind_siblings(
        ["--TESTCD"].into_iter(),
        &[],
        None,
        &table,
        &Budget::default(),
    ) {
        Err(VlmBindingError::UnknownColumn(message)) => assert_eq!(
            message,
            "where clause or output column --TESTCD is not a column of the submitted table"
        ),
        Err(other) => panic!("expected unknown_column, got {other:?}"),
        Ok(_) => panic!("an unexpandable name stays verbatim"),
    }

    // The fixed projection names are not `Plain`/`Prefixed` —
    // they never resolve against the schema at all.
    let siblings = bind_siblings(
        std::iter::empty(),
        &[
            "variable_name".to_string(),
            "variable_value".to_string(),
            "row_number".to_string(),
            "define_vlm_ccode".to_string(),
        ],
        Some("RS"),
        &table,
        &Budget::default(),
    )
    .expect("projection names are not schema columns");
    assert!(siblings.names.is_empty());
}

/// The failure mapping preserves the exact status and diagnostic
/// code of every variant; capacity failures follow the ordinary
/// evaluation-error mapping.
#[test]
fn binding_errors_map_to_their_report_shape() {
    let cases: Vec<(VlmBindingError, ExecutionStatus, &str)> = vec![
        (
            VlmBindingError::MissingReference("m".to_string()),
            ExecutionStatus::Incomplete,
            "missing_reference",
        ),
        (
            VlmBindingError::UnsupportedComparator("m".to_string()),
            ExecutionStatus::Unsupported,
            "unsupported_vlm_comparator",
        ),
        (
            VlmBindingError::UnknownColumn("m".to_string()),
            ExecutionStatus::Incomplete,
            "unknown_column",
        ),
        (
            VlmBindingError::InvalidRangeValue("m".to_string()),
            ExecutionStatus::Incomplete,
            "invalid_vlm_range_value",
        ),
        (
            EvaluationError::CapacityExceeded {
                resource: CapacityResource::WorkingSet,
                needed: 2,
                limit: 1,
            }
            .into(),
            ExecutionStatus::Error,
            "evaluation_error",
        ),
    ];
    for (error, status, code) in cases {
        let (actual_status, diagnostic) = error.into_failure();
        assert_eq!(actual_status, status);
        assert_eq!(diagnostic.code, code);
        assert_eq!(diagnostic.path, None);
    }
}

/// The slots reservation precedes every reference diagnostic: a
/// binding whose working budget cannot lease the slots reports
/// capacity even when the first item is malformed.
#[test]
fn slots_reservation_precedes_reference_diagnostics() {
    let xml = mutated(r#"<ItemRef ItemOID="IT.RS.RSCAT.CC">"#, r#"<ItemRef>"#);
    let define = parse_define(&xml);
    let budget = Budget::new(Some(1), None);
    match bind_value_list(&define, dataset(&define), "RSCAT", &budget) {
        Err(VlmBindingError::Evaluation(EvaluationError::CapacityExceeded { .. })) => {}
        other => panic!(
            "the slots reservation precedes the malformed item, got {}",
            match other {
                Err(error) => format!("{error:?}"),
                Ok(ValueListBinding::Bound(_)) => "bound items".to_string(),
                Ok(ValueListBinding::Skip { code, .. }) => format!("skip {code}"),
            }
        ),
    }
}

/// Float32 `CheckValue`s parse as Float32, not as widened Float64:
/// the shortest decimal `0.1` hits the same bits as the column cell,
/// and signed zero normalizes like the other numeric types.
#[test]
fn float32_values_parse_in_the_target_width() {
    let clause = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSCAT">
          <CheckValue>CC-CLASS</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    let float = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="IN" def:ItemOID="IT.RS.RSFLOAT">
          <CheckValue>0.1</CheckValue>
          <CheckValue>-0</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    let xml = mutated(clause, float);
    let define = parse_define(&xml);
    let table = table_metadata(&[
        ("RSFLOAT", DataType::Float32),
        ("RSCAT", DataType::Utf8),
        ("RSTESTCD", DataType::Utf8),
    ]);
    let prepared = prepare(bind(&define, "RSCAT"), &table).expect("the ranges prepare");
    let range = &prepared.items[0].ranges[0];
    let PreparedValues::Float32(values) = &range.values else {
        panic!("a Float32 column parses Float32 values");
    };
    assert_eq!(values[0], Some(0.1f32.to_bits()));
    assert_eq!(values[1], Some(0.0f32.to_bits()));
    let column: ArrayRef = Arc::new(Float32Array::from(vec![
        Some(0.1),
        Some(-0.0),
        Some(0.2),
        None,
    ]));
    assert!(range_matches(range, &column, 0).unwrap());
    assert!(range_matches(range, &column, 1).unwrap());
    assert!(!range_matches(range, &column, 2).unwrap());
    assert!(!range_matches(range, &column, 3).unwrap());
}

/// Decimal `CheckValue`s are interpreted exactly in the target
/// column's precision/scale: exponent notation is lossless, extra
/// zero fraction digits collapse, and equivalent scale spellings match.
#[test]
fn decimal_values_parse_exactly_for_the_target_scale() {
    let clause = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSCAT">
          <CheckValue>CC-CLASS</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    let decimal = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="IN" def:ItemOID="IT.RS.RSFLOAT">
          <CheckValue>1.23e2</CheckValue>
          <CheckValue>1.200000</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    let xml = mutated(clause, decimal);
    let define = parse_define(&xml);
    let table = table_metadata(&[
        ("RSFLOAT", DataType::Decimal128(10, 2)),
        ("RSCAT", DataType::Utf8),
        ("RSTESTCD", DataType::Utf8),
    ]);
    let prepared = prepare(bind(&define, "RSCAT"), &table).expect("the ranges prepare");
    let range = &prepared.items[0].ranges[0];
    let PreparedValues::Decimal(values) = &range.values else {
        panic!("a Decimal128 column parses exact decimal values");
    };
    assert_eq!(values[0], Some((123, 0)));
    assert_eq!(values[1], Some((12, 1)));
    let column: ArrayRef = Arc::new(
        Decimal128Array::from(vec![Some(12300), Some(120), Some(121), None])
            .with_precision_and_scale(10, 2)
            .unwrap(),
    );
    assert!(range_matches(range, &column, 0).unwrap());
    assert!(range_matches(range, &column, 1).unwrap());
    assert!(!range_matches(range, &column, 2).unwrap());
    assert!(!range_matches(range, &column, 3).unwrap());
}

/// Nonzero digits beyond the target scale, precision overflow, and
/// malformed decimal text are binding errors; nothing rounds them
/// into range.
#[test]
fn decimal_invalid_values_are_binding_errors() {
    let clause = r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSCAT">
          <CheckValue>CC-CLASS</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#;
    for value in ["1.234", "12345678901", "1x"] {
        let decimal = format!(
            r#"<def:WhereClauseDef OID="WC.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSFLOAT">
          <CheckValue>{value}</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>"#
        );
        let xml = mutated(clause, &decimal);
        let define = parse_define(&xml);
        let table = table_metadata(&[
            ("RSFLOAT", DataType::Decimal128(10, 2)),
            ("RSCAT", DataType::Utf8),
            ("RSTESTCD", DataType::Utf8),
        ]);
        assert!(
            matches!(
                prepare(bind(&define, "RSCAT"), &table),
                Err(VlmBindingError::InvalidRangeValue(_))
            ),
            "{value} must be invalid at Decimal128(10, 2)"
        );
    }
}

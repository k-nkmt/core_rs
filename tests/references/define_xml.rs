//! Define-XML 2.0/2.1 loading: version and namespace identity,
//! Study/MetaDataVersion selection, duplicate and dangling-reference
//! diagnostics, the borrowed resolution API, and the cached Arrow
//! projections (`dataset_table`/`variable_table`) — order, types, and
//! values included — plus the shared result/working budget
//! reservation.

use arrow_array::{Array, BooleanArray, StringArray};
use arrow_schema::DataType;
use core_rs::{Budget, DatasetResolution, DefineMetadata, DefineVersion};

const V21: &str = include_str!("../fixtures/define_xml/v21.xml");
const V20: &str = include_str!("../fixtures/define_xml/v20.xml");

fn document(ns: &str, declared: Option<&str>, origin: &str, extra: &str) -> String {
    let declared = declared.map_or(String::new(), |text| format!(" d:DefineVersion=\"{text}\""));
    format!(
        r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:d="{ns}">
<Study OID="S1"><MetaDataVersion OID="M1"{declared}>
<ItemGroupDef OID="IG.AE" Name="AE">
  <ItemRef ItemOID="IT.AE.AEDUR"/><ItemRef ItemOID="IT.AE.AETERM"/>
</ItemGroupDef>
<ItemGroupDef OID="IG.AE2" Name="ae">
  <ItemRef ItemOID="IT.OTHER.AEDUR"/>
</ItemGroupDef>
<ItemDef OID="IT.AE.AEDUR" Name="AEDUR"><Description><TranslatedText>Duration</TranslatedText></Description><d:Origin Type="{origin}"/></ItemDef>
<ItemDef OID="IT.AE.AETERM" Name="AETERM"><Description><TranslatedText>Term</TranslatedText></Description></ItemDef>
<ItemDef OID="IT.OTHER.AEDUR" Name="AEDUR"><d:Origin Type="Other"/></ItemDef>
{extra}
</MetaDataVersion></Study></ODM>"#
    )
}

fn parse(xml: &str) -> Result<DefineMetadata, core_rs::DefineXmlError> {
    DefineMetadata::from_xml(xml, None, None, &Budget::default())
}

fn utf8(batch: &arrow_array::RecordBatch, column: usize, row: usize) -> Option<String> {
    let array = batch
        .column(column)
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap();
    if array.is_null(row) {
        None
    } else {
        Some(array.value(row).to_string())
    }
}

fn boolean(batch: &arrow_array::RecordBatch, column: usize, row: usize) -> Option<bool> {
    let array = batch
        .column(column)
        .as_any()
        .downcast_ref::<BooleanArray>()
        .unwrap();
    if array.is_null(row) {
        None
    } else {
        Some(array.value(row))
    }
}

#[test]
fn parses_define_21_fixture_and_projects_cached_tables() {
    let define = parse(V21).unwrap();
    assert_eq!(define.version(), DefineVersion::V2_1);
    assert_eq!(define.study_oid(), "S1");
    assert_eq!(define.metadata_version_oid(), "M1");
    assert_eq!(
        define
            .datasets()
            .iter()
            .map(|dataset| dataset.oid())
            .collect::<Vec<_>>(),
        ["IG.AE", "IG.AE2", "IG.DM"]
    );

    let datasets = define.dataset_table();
    assert_eq!(datasets.num_rows(), 3);
    assert_eq!(
        datasets
            .schema()
            .fields()
            .iter()
            .map(|field| (
                field.name().as_str(),
                field.data_type(),
                field.is_nullable()
            ))
            .collect::<Vec<_>>(),
        [
            ("item_group_oid", &DataType::Utf8, false),
            ("define_dataset_name", &DataType::Utf8, false),
        ]
    );
    let oids: Vec<_> = (0..3).map(|row| utf8(datasets, 0, row)).collect();
    let names: Vec<_> = (0..3).map(|row| utf8(datasets, 1, row)).collect();
    assert_eq!(
        oids,
        [
            Some("IG.AE".into()),
            Some("IG.AE2".into()),
            Some("IG.DM".into())
        ]
    );
    assert_eq!(
        names,
        [Some("AE".into()), Some("ae".into()), Some("DM".into())]
    );

    let variables = define.variable_table();
    assert_eq!(variables.num_rows(), 4);
    assert_eq!(
        variables
            .schema()
            .fields()
            .iter()
            .map(|field| (
                field.name().as_str(),
                field.data_type(),
                field.is_nullable()
            ))
            .collect::<Vec<_>>(),
        [
            ("item_group_oid", &DataType::Utf8, false),
            ("item_oid", &DataType::Utf8, false),
            ("define_variable_name", &DataType::Utf8, false),
            ("define_variable_label", &DataType::Utf8, true),
            ("define_variable_origin_type", &DataType::Utf8, true),
            ("define_variable_is_collected", &DataType::Boolean, true),
        ]
    );
    // Direct ItemRef document order wins over `OrderNumber`: AEDUR
    // (OrderNumber 20) precedes AETERM (OrderNumber 10).
    let item_oids: Vec<_> = (0..4).map(|row| utf8(variables, 1, row)).collect();
    assert_eq!(
        item_oids,
        [
            Some("IT.AE.AEDUR".into()),
            Some("IT.AE.AETERM".into()),
            Some("IT.AE2.AEDUR".into()),
            Some("IT.DM.DOMAIN".into())
        ]
    );
    let names: Vec<_> = (0..4).map(|row| utf8(variables, 2, row)).collect();
    assert_eq!(
        names,
        [
            Some("AEDUR".into()),
            Some("AETERM".into()),
            Some("AEDUR".into()),
            Some("DOMAIN".into())
        ]
    );
    // Entity escapes resolve to text; a comment inside the text
    // concatenates the surrounding nodes; CDATA joins as text; the
    // empty `TranslatedText` is `Some("")`.
    let labels: Vec<_> = (0..4).map(|row| utf8(variables, 3, row)).collect();
    assert_eq!(
        labels,
        [
            Some("Duration & exposure".into()),
            Some(String::new()),
            None,
            Some("Domain abbrev".into())
        ]
    );
    // A first `Origin` without `Type` wins over a later typed one.
    let origins: Vec<_> = (0..4).map(|row| utf8(variables, 4, row)).collect();
    assert_eq!(
        origins,
        [Some("Collected".into()), None, None, Some("Derived".into())]
    );
    let collected: Vec<_> = (0..4).map(|row| boolean(variables, 5, row)).collect();
    assert_eq!(collected, [Some(true), None, None, Some(false)]);
}

#[test]
fn parses_define_20_fixture_collection_state() {
    let define = parse(V20).unwrap();
    assert_eq!(define.version(), DefineVersion::V2_0);
    let DatasetResolution::Unique(lb) = define.resolve_dataset("lb", None) else {
        panic!("LB must resolve uniquely");
    };
    assert_eq!(
        lb.variable_named("LBORRES").unwrap().is_collected(),
        Some(true)
    );
    assert_eq!(
        lb.variable_named("LBTEST").unwrap().is_collected(),
        Some(false)
    );
    assert_eq!(lb.variable_named("LBTEST").unwrap().label(), None);
    let variables = define.variable_table();
    let collected: Vec<_> = (0..2).map(|row| boolean(variables, 5, row)).collect();
    assert_eq!(collected, [Some(true), Some(false)]);
}

#[test]
fn resolves_oid_exact_name_and_ambiguity() {
    let define = parse(V21).unwrap();
    assert_eq!(
        define.resolve_dataset("AE", None),
        DatasetResolution::Ambiguous
    );
    let DatasetResolution::Unique(second) = define.resolve_dataset("anything", Some("IG.AE2"))
    else {
        panic!("explicit OID must resolve before the name");
    };
    assert_eq!(second.oid(), "IG.AE2");
    let DatasetResolution::Unique(dm) = define.resolve_dataset("dm", None) else {
        panic!("case-insensitive name must resolve");
    };
    assert_eq!(dm.oid(), "IG.DM");
    assert_eq!(
        define.resolve_dataset("AE", Some("IG.NO")),
        DatasetResolution::Missing
    );
    assert_eq!(
        define.resolve_dataset("VS", None),
        DatasetResolution::Missing
    );
    // Names are exact within a group and shared names stay separate
    // per ItemGroup.
    let DatasetResolution::Unique(first) = define.resolve_dataset("x", Some("IG.AE")) else {
        panic!("explicit OID must resolve");
    };
    assert_eq!(first.variable_named("AEDUR").unwrap().oid(), "IT.AE.AEDUR");
    assert_eq!(
        second.variable_named("AEDUR").unwrap().oid(),
        "IT.AE2.AEDUR"
    );
    assert!(first.variable_named("aedur").is_none());
}

#[test]
fn selects_study_and_metadata_version_oids() {
    let good = document(
        "http://www.cdisc.org/ns/def/v2.1",
        Some("2.1.0"),
        "Collected",
        "",
    );
    let two = good.replace(
        "</Study></ODM>",
        r#"</Study><Study OID="S2"><MetaDataVersion OID="M2" d:DefineVersion="2.1.0"/></Study></ODM>"#,
    );
    assert!(parse(&two).is_err());
    let define =
        DefineMetadata::from_xml(&two, Some("S2"), Some("M2"), &Budget::default()).unwrap();
    assert_eq!(define.study_oid(), "S2");
    assert_eq!(define.metadata_version_oid(), "M2");
    assert!(define.datasets().is_empty());
    assert_eq!(define.dataset_table().num_rows(), 0);
    assert_eq!(define.variable_table().num_rows(), 0);

    // A MetaDataVersion OID repeated under a different Study is
    // legal; selection narrows by study OID alone and may stay
    // ambiguous until both OIDs are given.
    let repeated = good.replace(
        "</Study></ODM>",
        r#"</Study><Study OID="S2"><MetaDataVersion OID="M1" d:DefineVersion="2.1.0"/></Study></ODM>"#,
    );
    let define = DefineMetadata::from_xml(&repeated, Some("S2"), None, &Budget::default()).unwrap();
    assert_eq!(define.study_oid(), "S2");
    assert_eq!(define.metadata_version_oid(), "M1");
}

#[test]
fn rejects_duplicate_ids_and_dangling_references() {
    let good = document(
        "http://www.cdisc.org/ns/def/v2.1",
        Some("2.1.0"),
        "Collected",
        "",
    );
    for xml in [
        good.replace(
            "<ItemRef ItemOID=\"IT.AE.AEDUR\"/>",
            "<ItemRef ItemOID=\"IT.AE.AEDUR\"/><ItemRef ItemOID=\"IT.AE.AEDUR\"/>",
        ),
        good.replace(
            "<ItemRef ItemOID=\"IT.AE.AEDUR\"/>",
            "<ItemRef ItemOID=\"IT.MISSING\"/>",
        ),
        good.replace(
            "<ItemDef OID=\"IT.OTHER.AEDUR\"",
            "<ItemDef OID=\"IT.AE.AEDUR\"",
        ),
        // Duplicate variable name within one ItemGroup through
        // different ItemOIDs.
        good.replace(
            "<ItemRef ItemOID=\"IT.AE.AETERM\"/>",
            "<ItemRef ItemOID=\"IT.AE2.AEDUR\"/>",
        )
        .replace(
            "</MetaDataVersion>",
            "<ItemDef OID=\"IT.AE2.AEDUR\" Name=\"AEDUR\"/></MetaDataVersion>",
        ),
        good.replace(
            "ItemGroupDef OID=\"IG.AE\"",
            "ItemGroupDef OID=\"IG.AE2\"",
        ),
        good.replace("Study OID=\"S1\"", "Study OID=\"\""),
        good.replace("ItemGroupDef OID=\"IG.AE\" Name=\"AE\"", "ItemGroupDef OID=\"IG.AE\" Name=\"\""),
        good.replace(
            "ItemRef ItemOID=\"IT.AE.AEDUR\"",
            "ItemRef ItemOID=\"\"",
        ),
        good.replace(
            "</Study></ODM>",
            r#"</Study><Study OID="S1"><MetaDataVersion OID="M9" d:DefineVersion="2.1.0"/></Study></ODM>"#,
        ),
    ] {
        assert!(parse(&xml).is_err(), "{xml}");
    }
    // Duplicate MetaDataVersion OID within one Study.
    let two_mdvs = good.replace(
        "</MetaDataVersion></Study>",
        r#"</MetaDataVersion><MetaDataVersion OID="M1" d:DefineVersion="2.1.0"/></Study>"#,
    );
    assert!(parse(&two_mdvs).is_err());
}

#[test]
fn validates_declared_version_shape_and_namespace() {
    let ns = "http://www.cdisc.org/ns/def/v2.1";
    let good = document(ns, Some("2.1.0"), "Collected", "");
    for xml in [
        // No namespaced DefineVersion attribute at all.
        document(ns, None, "Collected", ""),
        // Unnamespaced DefineVersion.
        document(ns, Some("2.1.0"), "Collected", "").replace("d:DefineVersion", "DefineVersion"),
        good.replace("2.1.0", "2.1.bad"),
        good.replace("2.1.0", "2.1.0.1"),
        good.replace("2.1.0", "2.1."),
        good.replace("2.1.0", "2.0.0"),
        good.replace("2.1.0", "x.y.z"),
    ] {
        assert!(parse(&xml).is_err(), "{xml}");
    }
    // Two components without a patch are valid, as is a numeric patch.
    parse(&document(ns, Some("2.1"), "Collected", "")).unwrap();
    parse(&good).unwrap();
    // Mixed 2.0/2.1 namespaces are rejected even when the attribute
    // agrees.
    let mixed = document("http://www.cdisc.org/ns/def/v2.1", Some("2.0"), "CRF", "");
    assert!(parse(&mixed).is_err());
    let both_ns = good.replace(
        "<d:Origin Type=\"Collected\"/>",
        r#"<other:Origin xmlns:other="http://www.cdisc.org/ns/def/v2.0" Type="CRF"/>"#,
    );
    assert!(parse(&both_ns).is_err());
}

#[test]
fn rejects_dtd_and_unknown_entities_but_not_lookalikes() {
    for xml in [
        "<!DOCTYPE x><x/>".to_string(),
        "<!DOCTYPE x [<!ENTITY e \"v\">]><x>&e;</x>".to_string(),
        document(
            "http://www.cdisc.org/ns/def/v2.1",
            Some("2.1.0"),
            "Collected",
            "",
        )
        .replace(
            "<TranslatedText>Duration</TranslatedText>",
            "<TranslatedText>&undefined;</TranslatedText>",
        ),
        "<ODM>".to_string(),
    ] {
        assert!(parse(&xml).is_err(), "{xml}");
    }
    // A comment that only mentions the tokens is harmless text, and
    // standard escapes parse as content.
    let good = document(
        "http://www.cdisc.org/ns/def/v2.1",
        Some("2.1.0"),
        "Collected",
        "",
    )
    .replace("</Study>", "<!-- DOCTYPE and ENTITY words --></Study>")
    .replace(
        "<TranslatedText>Duration</TranslatedText>",
        "<TranslatedText>A &amp; B &lt;x&gt;</TranslatedText>",
    );
    let define = parse(&good).unwrap();
    let DatasetResolution::Unique(ae) = define.resolve_dataset("x", Some("IG.AE")) else {
        panic!("explicit OID must resolve");
    };
    assert_eq!(
        ae.variable_named("AEDUR").unwrap().label(),
        Some("A & B <x>")
    );
}

#[test]
fn holds_and_releases_metadata_reservation() {
    let budget = Budget::default();
    let before = budget.usage();
    let result_bytes;
    {
        let define = DefineMetadata::from_xml(V21, None, None, &budget).unwrap();
        let during = budget.usage();
        assert!(during.1 > before.1);
        result_bytes = during.1;
        drop(define);
    }
    assert_eq!(budget.usage(), before);
    assert!(result_bytes > 0);

    // A result limit just below the retained bytes rejects the parse
    // and returns both pools to their prior usage.
    let tight = Budget::new(None, Some(result_bytes - 1));
    let baseline = tight.usage();
    assert!(DefineMetadata::from_xml(V21, None, None, &tight).is_err());
    assert_eq!(tight.usage(), baseline);

    // The duplicate-detection scratch is working memory — a
    // one-byte working limit fails while result space is open.
    let working_tight = Budget::new(Some(1), None);
    let baseline = working_tight.usage();
    assert!(DefineMetadata::from_xml(V21, None, None, &working_tight).is_err());
    assert_eq!(working_tight.usage(), baseline);
}

/// A projected buffer keeps the result reservation after the
/// metadata drops: cloned batches and detached raw buffers — string
/// payload and Boolean bits — pin it until the last view drops.
#[test]
fn projected_buffers_retain_reservation_after_metadata_drop() {
    let budget = Budget::default();
    let define = DefineMetadata::from_xml(V21, None, None, &budget).unwrap();
    let datasets = define.dataset_table().clone();
    let variables = define.variable_table().clone();
    // Detach raw buffers beyond the batch clones: the string payload
    // and the Boolean values bitmap.
    let names = datasets
        .column(1)
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap();
    let names_payload = names.values().clone();
    let collected = variables
        .column(5)
        .as_any()
        .downcast_ref::<BooleanArray>()
        .unwrap();
    let collected_bits = collected.values().inner().clone();

    drop(define);
    assert!(budget.usage().1 > 0);

    drop(datasets);
    drop(variables);
    assert!(budget.usage().1 > 0);

    drop(names_payload);
    assert!(budget.usage().1 > 0);

    drop(collected_bits);
    assert_eq!(budget.usage().1, 0);
}

fn standards_document(standards: &str, standard_oid: &str) -> String {
    format!(
        r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
{standards}
<ItemGroupDef OID="IG.DM" Name="DM" def:Class="Special-Purpose" def:StandardOID="{standard_oid}"/>
</MetaDataVersion></Study></ODM>"#
    )
}

#[test]
fn parses_define_21_standards_and_item_group_standard_oid_verbatim() {
    let xml = standards_document(
        r#"<def:Standards>
  <def:Standard OID="STD.1" Name="STDTMIG" Type="IG" Version="3.3" PublishingSet="SDTM" Status="Final"/>
  <def:Standard OID="STD.2" Name="SDTM" Type="MODEL" Version="2.0"/>
</def:Standards>"#,
        "STD.1",
    );
    let define = parse(&xml).unwrap();
    assert_eq!(define.standards().len(), 2);
    let standard = define.standard("STD.1").expect("STD.1 resolves");
    assert_eq!(standard.oid(), "STD.1");
    assert_eq!(standard.name(), "STDTMIG");
    assert_eq!(standard.standard_type(), Some("IG"));
    assert_eq!(standard.version(), Some("3.3"));
    assert_eq!(standard.publishing_set(), Some("SDTM"));
    assert_eq!(standard.status(), Some("Final"));
    assert_eq!(define.standard("std.1"), None, "OID lookup is exact");
    let dataset = define
        .datasets()
        .iter()
        .find(|dataset| dataset.oid() == "IG.DM")
        .unwrap();
    assert_eq!(dataset.standard_oid(), Some("STD.1"));
    assert_eq!(dataset.class(), Some("Special-Purpose"));
}

#[test]
fn define_20_has_no_standards_or_standard_oid() {
    let define = parse(V20).unwrap();
    assert!(define.standards().is_empty());
    assert!(
        define
            .datasets()
            .iter()
            .all(|dataset| dataset.standard_oid().is_none())
    );
}

#[test]
fn duplicate_standard_oid_is_a_structural_error() {
    let xml = standards_document(
        r#"<def:Standards>
  <def:Standard OID="STD.1" Name="SDTMIG" Type="IG" Version="3.3"/>
  <def:Standard OID="STD.1" Name="SDTMIG-MD" Type="IG" Version="1.0"/>
</def:Standards>"#,
        "STD.1",
    );
    let error = parse(&xml).unwrap_err();
    assert!(
        error.to_string().contains("duplicate Standard OID"),
        "unexpected error: {error}"
    );
}

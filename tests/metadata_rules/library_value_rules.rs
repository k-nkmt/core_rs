//! `Value Check against Library Metadata`: the CT-linked cell
//! check — each raw column projects `(variable_name, variable_value,
//! row_number)` while the scanned field's Library variable resolves
//! its single linked codelist code, and the conditioned CT bodies
//! supply that code's eligibility, candidate terms, and submission
//! value per field. The reduced CORE-900001 shape pins the
//! `Codelist Code` attribute selection, the four `all` conjuncts,
//! and the codelist code/submission-value outputs.

use crate::common::*;
use arrow_array::{ArrayRef, Int32Array, RecordBatch};
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    Budget, CheckOutcome, CtMetadata, CtPackageId, DatasetEntry, ExecutionStatus, LibraryMetadata,
    OutputValue, ReferenceData, evaluate_rule_on_submission_with_references,
};
use std::collections::HashMap;
use std::sync::Arc;

/// A `load_table` closure for rules that must never read a table.
fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("the check must fail before any table read")
}

fn loader(
    batches: Vec<RecordBatch>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> {
    let mut batches = Some(batches);
    move |_| Ok(batches.take())
}

fn rule_yaml(sensitivity: &str, outcome: &str, operations: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: LIBTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Value Check against Library Metadata\n\
         Sensitivity: {sensitivity}\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {outcome}\
         {operations}\
         Check:\n{check}"
    )
}

/// The reduced CORE-900001 shape: the field's conditioned candidate
/// list must be non-empty, its linked code must sit in the
/// non-extensible `Codelist Code` selection, the cell must be
/// non-empty, and the value must not be a substring of any
/// candidate term value.
const CORE_2123_CHECK: &str = "  all:\n    - name: library_variable_ccode_values\n      operator: non_empty\n    - name: library_variable_ccode\n      operator: is_contained_by\n      value: $non_extensible_codelist_codes\n    - name: variable_value\n      operator: non_empty\n    - name: variable_value\n      operator: is_not_substring_of\n      value: library_variable_ccode_values\n";

/// The self-id `get_codelist_attributes` operation — `name` equals
/// the id upstream — restricted to non-extensible SDTM codelists.
const CT_OPERATION: &str = "Operations:\n  - id: $non_extensible_codelist_codes\n    operator: get_codelist_attributes\n    name: $non_extensible_codelist_codes\n    ct_attribute: Codelist Code\n    ct_conditions:\n      - Extensible: 'No'\n      - Standard Type: sdtm\n";

const OUTCOME: &str = "Outcome:\n  Message: value not in CT codelist\n  Output Variables: [variable_name, variable_value, library_variable_ccode, library_variable_codelist_value]\n";

/// The `AE` library: `AEYN` links `C66742`, `AEOPT` `C66739`,
/// `AEEXT` the extensible `C88888`, `AEMULTI` two codes, and
/// `AETERM`/`AESEQ` carry no codelist link.
const IG_JSON: &str = r#"{
    "version": "3.4",
    "_links": {
        "self": {"href": "/mdr/sdtmig/3-4"},
        "model": {"href": "/mdr/sdtm/2-0"}
    },
    "classes": [
        {
            "name": "Events",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "AE",
                    "ordinal": "1",
                    "datasetVariables": [
                        {"name": "AETERM", "ordinal": "1", "simpleDatatype": "Char"},
                        {"name": "AESEQ", "ordinal": "2", "simpleDatatype": "Num"},
                        {
                            "name": "AEYN",
                            "ordinal": "3",
                            "simpleDatatype": "Char",
                            "_links": {"codelist": [{"href": "/mdr/ct/sdtmct-2024-09-27/C66742"}]}
                        },
                        {
                            "name": "AEOPT",
                            "ordinal": "4",
                            "simpleDatatype": "Char",
                            "_links": {"codelist": [{"href": "/mdr/ct/sdtmct-2024-09-27/C66739"}]}
                        },
                        {
                            "name": "AEEXT",
                            "ordinal": "5",
                            "simpleDatatype": "Char",
                            "_links": {"codelist": [{"href": "/mdr/ct/sdtmct-2024-09-27/C88888"}]}
                        },
                        {
                            "name": "AEMULTI",
                            "ordinal": "6",
                            "simpleDatatype": "Char",
                            "_links": {"codelist": [
                                {"href": "/mdr/ct/sdtmct-2024-09-27/C66742"},
                                {"href": "/mdr/ct/sdtmct-2024-09-27/C66739"}
                            ]}
                        }
                    ]
                }
            ]
        }
    ]
}"#;

/// SDTM CT 2024-09-27: `C66742`/`NY` terms `Y`, `N`, `NO DATA`;
/// `C66739`/`OPTS` terms `OPT1`, `OPT2`; `C88888` is extensible.
const SDTM_2024: &str = r#"{
    "version": "2024-09-27",
    "codelists": [
        {
            "conceptId": "C66742",
            "submissionValue": "NY",
            "extensible": "false",
            "terms": [
                {"conceptId": "C1", "submissionValue": "Y"},
                {"conceptId": "C2", "submissionValue": "N"},
                {"conceptId": "C3", "submissionValue": "NO DATA"}
            ]
        },
        {
            "conceptId": "C66739",
            "submissionValue": "OPTS",
            "extensible": "false",
            "terms": [
                {"conceptId": "C4", "submissionValue": "OPT1"},
                {"conceptId": "C5", "submissionValue": "OPT2"}
            ]
        },
        {
            "conceptId": "C88888",
            "submissionValue": "EXTLIST",
            "extensible": "true",
            "terms": [
                {"conceptId": "C6", "submissionValue": "X1"}
            ]
        }
    ]
}"#;

/// SDTM CT 2025-03-28 republishes `C66742` with an added `U` term —
/// loading both versions merges the code's candidates; selecting
/// the older package keeps `U` out.
const SDTM_2025: &str = r#"{
    "version": "2025-03-28",
    "codelists": [
        {
            "conceptId": "C66742",
            "submissionValue": "NY",
            "extensible": "false",
            "terms": [
                {"conceptId": "C7", "submissionValue": "U"}
            ]
        }
    ]
}"#;

fn library() -> Arc<LibraryMetadata> {
    Arc::new(
        LibraryMetadata::from_json("sdtmig", "3.4", IG_JSON, None, &Budget::default())
            .expect("the fixture parses"),
    )
}

fn package(package_id: &str, json: &str) -> Arc<CtMetadata> {
    Arc::new(
        CtMetadata::from_json(package_id, json, &Budget::default()).expect("the fixture parses"),
    )
}

fn sdtm_2024() -> Arc<CtMetadata> {
    package("sdtmct-2024-09-27", SDTM_2024)
}

fn sdtm_2025() -> Arc<CtMetadata> {
    package("sdtmct-2025-03-28", SDTM_2025)
}

fn references() -> ReferenceData {
    ReferenceData::new()
        .with_library(library())
        .with_ct_package(sdtm_2024())
        .expect("the package registers")
}

/// An `AE`-domain schema: `name` metadata and the fixed field set —
/// `AESEQ` `Int32` proves unlinked numeric columns stay on the real
/// dtype scan.
fn ae_schema() -> Arc<Schema> {
    let mut metadata = HashMap::new();
    metadata.insert("name".to_string(), "AE".to_string());
    Arc::new(
        Schema::new(vec![
            Field::new("AETERM", DataType::Utf8, true),
            Field::new("AESEQ", DataType::Int32, true),
            Field::new("AEYN", DataType::Utf8, true),
            Field::new("AEOPT", DataType::Utf8, true),
            Field::new("AEEXT", DataType::Utf8, true),
            Field::new("AEMULTI", DataType::Utf8, true),
        ])
        .with_metadata(metadata),
    )
}

fn ae_entry<'a>(schema: &'a Schema) -> DatasetEntry<'a> {
    DatasetEntry::new("ae.xpt")
        .with_name("AE")
        .with_domain("AE")
        .with_schema(schema)
}

fn int32(values: &[Option<i32>]) -> ArrayRef {
    Arc::new(Int32Array::from(values.to_vec())) as ArrayRef
}

/// The reduced CORE-900001 shape across three batches — an empty
/// middle chunk keeps original ordinals meaningful: only ineligible
/// cells fail. `AEYN` fails on `U` (no such term) and `OPT1` (a
/// term of `OPTS`, not `NY`); `AEOPT` fails on `Y` (a term of
/// `NY`, not `OPTS`); every other cell passes — null/empty needles,
/// a true nonwhole substring `OPT` of `OPT1`/`OPT2`, the `Y%`
/// LIKE-pattern needle matching `Y`, the extensible `AEEXT`, the
/// multi-linked `AEMULTI`, and the unlinked columns.
#[test]
fn linked_cells_fail_against_their_own_codelist() {
    let yaml = rule_yaml("Record", OUTCOME, CT_OPERATION, CORE_2123_CHECK);
    let schema = ae_schema();
    let columns = vec![
        ("AETERM", utf8(&[Some("X"), Some("Q"), None, Some("T")])),
        ("AESEQ", int32(&[Some(1), Some(2), Some(3), Some(4)])),
        ("AEYN", utf8(&[Some("Y%"), Some("U"), None, Some("OPT1")])),
        (
            "AEOPT",
            utf8(&[Some("OPT1"), Some("Y"), Some("OPT"), Some("OPT2")]),
        ),
        ("AEEXT", utf8(&[Some("X1"), Some("BADC"), Some(""), None])),
        (
            "AEMULTI",
            utf8(&[Some("GIBBERISH"), Some("OPT1"), None, Some("Y")]),
        ),
    ];
    let first = batch(
        schema.clone(),
        columns
            .iter()
            .map(|(name, array)| (*name, array.slice(0, 3)))
            .collect(),
    );
    let empty = batch(
        schema.clone(),
        columns
            .iter()
            .map(|(name, array)| (*name, array.slice(0, 0)))
            .collect(),
    );
    let last = batch(
        schema.clone(),
        columns
            .iter()
            .map(|(name, array)| (*name, array.slice(3, 1)))
            .collect(),
    );
    let additional = "  - id: $other\n    operator: get_codelist_attributes\n    ct_attribute: Term CCODE\n    ct_conditions:\n      - Extensible: 'Yes'\n";
    let composed_operations =
        CT_OPERATION.replacen("Operations:\n", &format!("Operations:\n{additional}"), 1);
    let variants = [
        yaml,
        rule_yaml("Record", OUTCOME, &composed_operations, CORE_2123_CHECK),
    ];
    for yaml in variants {
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[ae_entry(&schema)],
            &references(),
            &Budget::default(),
            loader(vec![first.clone(), empty.clone(), last.clone()]),
        )
        .expect("the loader does not fail");
        let report = select(report, "ae.xpt");
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        let findings = report.record_findings();
        let cells: Vec<(&str, usize, usize, usize)> = findings
            .iter()
            .map(|finding| {
                (
                    finding.variable_name().unwrap_or_default(),
                    finding.origin().batch_ordinal,
                    finding.origin().row_in_batch,
                    finding.origin().global_row,
                )
            })
            .collect();
        assert_eq!(
            cells,
            vec![("AEYN", 0, 1, 1), ("AEOPT", 0, 1, 1), ("AEYN", 2, 0, 3),],
            "findings sort row-major inside each original batch"
        );
        // Outputs: the raw name/value and the borrowed CT code plus the
        // conditioned codelist's submission value — `NY`, not `C66742`.
        let first = &findings[0];
        assert_eq!(first.variable_name(), Some("AEYN"));
        let values = first.values();
        assert_eq!(values[0].value(), &OutputValue::Text("AEYN".to_string()));
        assert_eq!(values[1].value(), &OutputValue::Text("U".to_string()));
        assert_eq!(values[2].value(), &OutputValue::Text("C66742".to_string()));
        assert_eq!(values[3].value(), &OutputValue::Text("NY".to_string()));
        // `OPT1` is a term of `OPTS` only — it still fails `AEYN`'s own
        // `NY` list; the second finding's borrowed code/submission
        // value come from `C66739`/`OPTS`.
        let second = &findings[1];
        assert_eq!(second.variable_name(), Some("AEOPT"));
        assert_eq!(
            second.values()[2].value(),
            &OutputValue::Text("C66739".to_string())
        );
        assert_eq!(
            second.values()[3].value(),
            &OutputValue::Text("OPTS".to_string())
        );
    }
}

/// Loading both packages merges `C66742`'s candidate terms: `U` is
/// a term of the 2025 republication and is accepted without an
/// explicit selection.
#[test]
fn unselected_packages_merge_candidates() {
    let yaml = rule_yaml("Record", OUTCOME, CT_OPERATION, CORE_2123_CHECK);
    let schema = ae_schema();
    let batches = vec![batch(
        schema.clone(),
        vec![
            ("AETERM", utf8(&[Some("A")])),
            ("AESEQ", int32(&[Some(1)])),
            ("AEYN", utf8(&[Some("U")])),
            ("AEOPT", utf8(&[Some("OPT1")])),
            ("AEEXT", utf8(&[Some("X1")])),
            ("AEMULTI", utf8(&[Some("Q")])),
        ],
    )];
    let references = ReferenceData::new()
        .with_library(library())
        .with_ct_package(sdtm_2024())
        .expect("the package registers")
        .with_ct_package(sdtm_2025())
        .expect("the package registers");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[ae_entry(&schema)],
        &references,
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert!(report.record_findings().is_empty());
}

/// `selected_ct_packages` restricts the bodies: the 2024 package's
/// `C66742` has no `U` term, so the same cell fails again.
#[test]
fn selected_package_restricts_candidates() {
    let yaml = rule_yaml("Record", OUTCOME, CT_OPERATION, CORE_2123_CHECK);
    let schema = ae_schema();
    let batches = vec![batch(
        schema.clone(),
        vec![
            ("AETERM", utf8(&[Some("A")])),
            ("AESEQ", int32(&[Some(1)])),
            ("AEYN", utf8(&[Some("U")])),
            ("AEOPT", utf8(&[Some("OPT1")])),
            ("AEEXT", utf8(&[Some("X1")])),
            ("AEMULTI", utf8(&[Some("Q")])),
        ],
    )];
    let references = ReferenceData::new()
        .with_library(library())
        .with_ct_package(sdtm_2024())
        .expect("the package registers")
        .with_ct_package(sdtm_2025())
        .expect("the package registers")
        .with_selected_ct_packages(vec![
            CtPackageId::parse("sdtmct-2024-09-27").expect("the literal id parses"),
        ]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[ae_entry(&schema)],
        &references,
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].variable_name(), Some("AEYN"));
    assert_eq!(
        findings[0].values()[1].value(),
        &OutputValue::Text("U".to_string())
    );
}

/// A missing Library reference reports `missing_library` before any
/// table read.
#[test]
fn missing_library_is_incomplete() {
    let yaml = rule_yaml("Record", OUTCOME, CT_OPERATION, CORE_2123_CHECK);
    let schema = ae_schema();
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024())
        .expect("the package registers");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[ae_entry(&schema)],
        &references,
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_library"));
}

/// A missing CT package reports `missing_reference` carrying the
/// operation's path — before the table loads.
#[test]
fn missing_ct_is_incomplete_with_the_operation_path() {
    let yaml = rule_yaml("Record", OUTCOME, CT_OPERATION, CORE_2123_CHECK);
    let schema = ae_schema();
    let references = ReferenceData::new().with_library(library());
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[ae_entry(&schema)],
        &references,
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "missing_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

/// A domain-less entry reports `missing_attribute` before the
/// table loads — the Library lookup needs the domain.
#[test]
fn missing_domain_is_incomplete() {
    let yaml = rule_yaml("Record", OUTCOME, CT_OPERATION, CORE_2123_CHECK);
    let schema = ae_schema();
    let entry = DatasetEntry::new("ae.xpt")
        .with_name("AE")
        .with_schema(&schema);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );
}

/// A missing table body reports `missing_input` — references
/// resolved first, so the loader still ran.
#[test]
fn missing_table_is_incomplete() {
    let yaml = rule_yaml("Record", OUTCOME, CT_OPERATION, CORE_2123_CHECK);
    let schema = ae_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[ae_entry(&schema)],
        &references(),
        &Budget::default(),
        |_| -> Result<Option<Vec<RecordBatch>>, String> { Ok(None) },
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_input"));
}

/// An out-of-scope dataset skips; an in-scope second entry still
/// evaluates through the same inventory.
#[test]
fn scope_skips_other_datasets() {
    let yaml = rule_yaml("Record", OUTCOME, CT_OPERATION, CORE_2123_CHECK).replace(
        "Domains:
    Include: [ALL]",
        "Domains:
    Include: [AE]",
    );
    let schema = ae_schema();
    let mut ts_metadata = HashMap::new();
    ts_metadata.insert("name".to_string(), "TS".to_string());
    let ts_schema = Arc::new(
        Schema::new(vec![Field::new("TSVAL", DataType::Utf8, true)]).with_metadata(ts_metadata),
    );
    let ts = DatasetEntry::new("ts.xpt")
        .with_name("TS")
        .with_domain("TS")
        .with_class("Trial Design")
        .with_schema(&ts_schema);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[ts, ae_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(vec![batch(
            schema.clone(),
            vec![
                ("AETERM", utf8(&[Some("A")])),
                ("AESEQ", int32(&[Some(1)])),
                ("AEYN", utf8(&[Some("U")])),
                ("AEOPT", utf8(&[Some("OPT1")])),
                ("AEEXT", utf8(&[Some("X1")])),
                ("AEMULTI", utf8(&[Some("Q")])),
            ],
        )]),
    )
    .expect("the loader does not fail");
    let [ts_report, ae_report] = report.reports() else {
        panic!("two dataset reports expected")
    };
    assert_eq!(ts_report.diagnostic().map(|d| d.code), Some("out_of_scope"));
    assert_eq!(ae_report.record_findings().len(), 1);
}

/// Unadopted cell shapes report `Unsupported` on the target entry
/// without loading its table.
#[test]
fn unadopted_cell_shapes_do_not_load_the_table() {
    let schema = ae_schema();
    let cases = [
        (
            "a non-Codelist Code attribute",
            rule_yaml(
                "Record",
                OUTCOME,
                &CT_OPERATION.replace("ct_attribute: Codelist Code", "ct_attribute: Term CCODE"),
                CORE_2123_CHECK,
            ),
        ),
        (
            "an unadopted check leaf",
            rule_yaml(
                "Record",
                OUTCOME,
                CT_OPERATION,
                &CORE_2123_CHECK.replace("operator: non_empty\n    - name: variable_value\n      operator: is_not_substring_of", "operator: empty\n    - name: variable_value\n      operator: is_not_substring_of"),
            ),
        ),
        (
            "the terms column as an output",
            rule_yaml(
                "Record",
                "Outcome:\n  Message: bad\n  Output Variables: [variable_name, library_variable_ccode_values]\n",
                CT_OPERATION,
                CORE_2123_CHECK,
            ),
        ),
        (
            "a $ output",
            rule_yaml(
                "Record",
                "Outcome:\n  Message: bad\n  Output Variables: [variable_name, $non_extensible_codelist_codes]\n",
                CT_OPERATION,
                CORE_2123_CHECK,
            ),
        ),
        (
            "Dataset sensitivity",
            rule_yaml("Dataset", OUTCOME, CT_OPERATION, CORE_2123_CHECK),
        ),
    ];
    for (case, yaml) in cases {
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[ae_entry(&schema)],
            &references(),
            &Budget::default(),
            never,
        )
        .unwrap();
        assert_eq!(report.status(), ExecutionStatus::Unsupported, "{case}");
        assert!(report.reports().is_empty(), "{case}");
        assert_eq!(
            report.diagnostic().unwrap().code,
            "unsupported_definition",
            "{case}"
        );
    }
}

/// The Library check never consumes Define-XML identity attributes:
/// an explicitly invalid `itemGroupOID` (empty text is invalid for
/// the Define projections) leaves the Library evaluation
/// untouched — the same cells fail and the OID is never read.
#[test]
fn library_check_ignores_define_identity_attributes() {
    let yaml = rule_yaml("Record", OUTCOME, CT_OPERATION, CORE_2123_CHECK);
    let schema = ae_schema();
    let batches = vec![batch(
        schema.clone(),
        vec![
            ("AETERM", utf8(&[Some("A")])),
            ("AESEQ", int32(&[Some(1)])),
            ("AEYN", utf8(&[Some("U")])),
            ("AEOPT", utf8(&[Some("OPT1")])),
            ("AEEXT", utf8(&[Some("X1")])),
            ("AEMULTI", utf8(&[Some("Q")])),
        ],
    )];
    let entry = DatasetEntry::new("ae.xpt")
        .with_name("AE")
        .with_domain("AE")
        .with_item_group_oid("")
        .with_schema(&schema);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].variable_name(), Some("AEYN"));
}

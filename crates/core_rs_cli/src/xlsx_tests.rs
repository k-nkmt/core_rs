use super::*;

fn cell_text_of(cell: &CellValue) -> String {
    match cell {
        CellValue::Text(text) => text.clone(),
        CellValue::Number(number) => format!("number:{number}"),
        CellValue::Blank => String::new(),
    }
}

#[test]
fn dataset_finding_values_are_human_readable() {
    let entry = serde_json::json!({
        "core_id": "CORE-1",
        "finding_kind": "dataset",
        "dataset": "LB",
        "message": "mismatch",
        "rows": [{"row": 2}, {"row": 5}],
        "values": {
            "TESTVAL": {"value": "1.20", "source_dataset": null, "contributions": []},
            "COUNT": {"value": 3, "source_dataset": null, "contributions": []}
        },
        "scalar_values": {"dataset_label": "Labs"},
        "matched_rows": [],
        "variable_findings": [],
    });
    let row = issue_detail_row(&entry);
    let variables = cell_text_of(&row[8]);
    let values = cell_text_of(&row[9]);
    assert!(
        variables.contains("TESTVAL") && variables.contains("dataset_label"),
        "{variables}"
    );
    assert!(
        values.contains("1.20") && values.contains("Labs"),
        "{values}"
    );
    assert!(!values.contains('{'), "raw JSON leaked: {values}");
    assert!(!values.contains("contributions"), "{values}");
    assert_eq!(cell_text_of(&row[6]), "2, 5");
}

#[test]
fn record_finding_row_is_numeric() {
    let entry = serde_json::json!({
        "core_id": "CORE-1",
        "finding_kind": "record",
        "dataset": "LB",
        "row": 7,
        "message": "too large",
        "values": {"TESTVAL": "1.20"},
    });
    let row = issue_detail_row(&entry);
    assert!(matches!(row[6], CellValue::Number(number) if number == 7.0));
}

#[test]
fn report_xlsx_sniffing_rejects_non_report_bytes() {
    assert!(!is_validation_report_xlsx(b"not a zip"));
    assert!(!is_validation_report_xlsx(&[]));
}

#[test]
fn conformance_rows_render_dictionaries_on_separate_rows_without_metrics() {
    let details = serde_json::json!({
        "engine_version": "0.1.0",
        "standard": "sdtmig",
        "version": "3.4",
        "substandard": null,
        "data_source": "sdtm",
        "controlled_terminology_packages": ["sdtmct-2025-03-28"],
        "define_xml_path": null,
        "stf_path": null,
        "external_dictionaries": [
            {"name": "meddra", "path": "/dicts/meddra"},
            {"name": "whodrug", "path": "/dicts/whodrug"},
            {"name": "loinc", "path": "/dicts/loinc"},
            {"name": "customdict", "path": "/dicts/custom"}
        ],
        "warnings": [],
    });
    let rows = conformance_rows(&details);
    let fields: Vec<String> = rows.iter().map(|row| cell_text_of(&row[0])).collect();
    assert_eq!(fields[0], "CORE Open Rust Engine Version");
    for removed in [
        "Datasets Decoded",
        "Table Loads Served",
        "Retained Arrow Bytes",
        "External Dictionaries",
    ] {
        assert!(!fields.iter().any(|f| f == removed), "{removed} present");
    }
    let value_of = |label: &str| {
        rows.iter()
            .find(|row| cell_text_of(&row[0]) == label)
            .map(|row| cell_text_of(&row[1]))
    };
    assert_eq!(value_of("MedDRA").as_deref(), Some("/dicts/meddra"));
    assert_eq!(value_of("WHODrug").as_deref(), Some("/dicts/whodrug"));
    assert_eq!(value_of("LOINC").as_deref(), Some("/dicts/loinc"));
    assert_eq!(value_of("customdict").as_deref(), Some("/dicts/custom"));
    assert_eq!(value_of("Med-RT"), None);
}

#[test]
fn conformance_rows_emit_zero_dictionary_rows_when_none_supplied() {
    let details = serde_json::json!({
        "engine_version": "0.1.0",
        "external_dictionaries": [],
        "warnings": [],
    });
    let rows = conformance_rows(&details);
    let fields: Vec<String> = rows.iter().map(|row| cell_text_of(&row[0])).collect();
    for label in ["MedDRA", "WHODrug", "LOINC", "Med-RT", "UNII", "SNOMED"] {
        assert!(!fields.iter().any(|f| f == label), "{label} present");
    }
}

#[test]
fn rules_report_diagnostic_renders_dataset_prefix_and_more_count() {
    let entry = serde_json::json!({
        "core_id": "CORE-1",
        "diagnostic": null,
        "dataset_diagnostics": [
            {"dataset": "AE", "status": "incomplete", "diagnostic": {"code": "evaluation_error", "message": "unknown column: \"VISIT\"", "path": "Match Datasets[0]"}},
            {"dataset": "LB", "status": "incomplete", "diagnostic": {"code": "evaluation_error", "message": "unknown column", "path": null}}
        ]
    });
    let text = rules_report_diagnostic(&entry);
    assert!(
        text.starts_with("[AE] evaluation_error: unknown column"),
        "{text}"
    );
    assert!(text.contains("(+1 more)"), "{text}");
    assert!(text.contains("(Match Datasets[0])"), "{text}");

    let single = serde_json::json!({
        "diagnostic": null,
        "dataset_diagnostics": [
            {"dataset": "DM", "status": "incomplete", "diagnostic": {"code": "missing_define", "message": "define missing", "path": null}}
        ]
    });
    let text = rules_report_diagnostic(&single);
    assert_eq!(text, "[DM] missing_define: define missing");

    let top_level = serde_json::json!({
        "diagnostic": {"code": "invalid_definition", "message": "bad rule", "path": null},
        "dataset_diagnostics": []
    });
    assert_eq!(
        rules_report_diagnostic(&top_level),
        "invalid_definition: bad rule"
    );
}

#[test]
fn truncate_cell_caps_long_text() {
    let long = "x".repeat(40000);
    let truncated = truncate_cell(&long);
    assert_eq!(truncated.chars().count(), CELL_CHAR_LIMIT);
    assert!(truncated.ends_with(TRUNCATION_SUFFIX));
    let short = "short".to_string();
    assert_eq!(truncate_cell(&short), short);
}

//! Deterministic 6-sheet XLSX rendering of the validation report payload.

use rust_xlsxwriter::{DocProperties, ExcelDateTime, Format, Workbook, Worksheet, XlsxError};
use serde_json::Value;
use std::fmt::Write as _;
use std::path::Path;

const CELL_CHAR_LIMIT: usize = 32767;
const TRUNCATION_SUFFIX: &str = " ... (truncated)";

fn zip_u16(bytes: &[u8], pos: usize) -> Option<usize> {
    let slice: [u8; 2] = bytes.get(pos..pos + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(slice) as usize)
}

fn zip_u32(bytes: &[u8], pos: usize) -> Option<usize> {
    let slice: [u8; 4] = bytes.get(pos..pos + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(slice) as usize)
}

fn zip_entry(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    if bytes.len() < 22 {
        return None;
    }
    let mut pos = bytes.len() - 22;
    loop {
        if bytes.get(pos..pos + 4) == Some(&[0x50, 0x4b, 0x05, 0x06]) {
            break;
        }
        if pos == 0 {
            return None;
        }
        pos -= 1;
    }
    let count = zip_u16(bytes, pos + 10)?;
    let mut cursor = zip_u32(bytes, pos + 16)?;
    for _ in 0..count {
        if bytes.get(cursor..cursor + 4) != Some(&[0x50, 0x4b, 0x01, 0x02]) {
            return None;
        }
        let method = zip_u16(bytes, cursor + 10)?;
        let compressed_size = zip_u32(bytes, cursor + 20)?;
        let name_len = zip_u16(bytes, cursor + 28)?;
        let extra_len = zip_u16(bytes, cursor + 30)?;
        let comment_len = zip_u16(bytes, cursor + 32)?;
        let local_offset = zip_u32(bytes, cursor + 42)?;
        let entry_name =
            std::str::from_utf8(bytes.get(cursor + 46..cursor + 46 + name_len)?).ok()?;
        if entry_name == name {
            let local_name_len = zip_u16(bytes, local_offset + 26)?;
            let local_extra_len = zip_u16(bytes, local_offset + 28)?;
            let data_start = local_offset + 30 + local_name_len + local_extra_len;
            let compressed = bytes.get(data_start..data_start + compressed_size)?;
            return match method {
                0 => Some(compressed.to_vec()),
                8 => {
                    let mut out = Vec::new();
                    std::io::Read::read_to_end(
                        &mut flate2::read::DeflateDecoder::new(compressed),
                        &mut out,
                    )
                    .ok()
                    .map(|_| out)
                }
                _ => None,
            };
        }
        cursor += 46 + name_len + extra_len + comment_len;
    }
    None
}

/// Confirms `.xlsx` bytes belong to a `core-rs` validation report workbook.
pub fn is_validation_report_xlsx(bytes: &[u8]) -> bool {
    let Some(workbook) = zip_entry(bytes, "xl/workbook.xml") else {
        return false;
    };
    let Ok(xml) = String::from_utf8(workbook) else {
        return false;
    };
    [
        "Conformance Details",
        "Dataset Details",
        "Issue Summary",
        "Issue Details",
        "Rules Report",
    ]
    .iter()
    .all(|sheet| xml.contains(&format!("name=\"{sheet}\"")))
}

fn truncate_cell(text: &str) -> String {
    if text.chars().count() <= CELL_CHAR_LIMIT {
        return text.to_string();
    }
    let budget = CELL_CHAR_LIMIT - TRUNCATION_SUFFIX.chars().count();
    let mut out: String = text.chars().take(budget).collect();
    out.push_str(TRUNCATION_SUFFIX);
    out
}

fn scalar_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn value_text(value: &Value) -> String {
    match value {
        Value::Array(items) => items.iter().map(scalar_text).collect::<Vec<_>>().join(", "),
        other => scalar_text(other),
    }
}

fn object_key_values(object: Option<&Value>) -> (String, String) {
    let Some(Value::Object(map)) = object else {
        return (String::new(), String::new());
    };
    let keys = map.keys().cloned().collect::<Vec<_>>().join(", ");
    let values = map.values().map(value_text).collect::<Vec<_>>().join(", ");
    (keys, values)
}

struct SheetTable {
    name: &'static str,
    headers: Vec<&'static str>,
    rows: Vec<Vec<CellValue>>,
    sha_columns: Vec<usize>,
    tabular: bool,
}

enum CellValue {
    Text(String),
    Number(f64),
    Blank,
}

impl CellValue {
    fn width_len(&self) -> usize {
        match self {
            Self::Text(text) => text.chars().count(),
            Self::Number(number) => number.to_string().len(),
            Self::Blank => 0,
        }
    }
}

fn text(value: &Value) -> CellValue {
    CellValue::Text(scalar_text(value))
}

fn text_array_joined(value: &Value, separator: &str) -> CellValue {
    match value {
        Value::Array(items) => CellValue::Text(
            items
                .iter()
                .map(scalar_text)
                .filter(|item| !item.is_empty())
                .collect::<Vec<_>>()
                .join(separator),
        ),
        other => text(other),
    }
}

fn number_or_text(value: &Value) -> CellValue {
    match value {
        Value::Number(number) => number
            .as_f64()
            .map_or_else(|| text(value), CellValue::Number),
        Value::Null => CellValue::Blank,
        other => text(other),
    }
}

fn dictionary_display_label(name: &str) -> &str {
    match name.to_ascii_lowercase().as_str() {
        "whodrug" => "WHODrug",
        "meddra" => "MedDRA",
        "loinc" => "LOINC",
        "medrt" => "Med-RT",
        "unii" => "UNII",
        "snomed" => "SNOMED",
        _ => name,
    }
}

fn conformance_rows(details: &Value) -> Vec<Vec<CellValue>> {
    let mut rows: Vec<(String, CellValue)> = vec![
        (
            "CORE Open Rust Engine Version".to_string(),
            text(&details["engine_version"]),
        ),
        ("Standard".to_string(), text(&details["standard"])),
        ("Version".to_string(), text(&details["version"])),
        ("Substandard".to_string(), text(&details["substandard"])),
        ("Data Source".to_string(), text(&details["data_source"])),
        (
            "Controlled Terminology Packages".to_string(),
            text_array_joined(&details["controlled_terminology_packages"], ", "),
        ),
        (
            "Define-XML Path".to_string(),
            text(&details["define_xml_path"]),
        ),
        ("STF Path".to_string(), text(&details["stf_path"])),
    ];
    if let Some(dictionaries) = details["external_dictionaries"].as_array() {
        for entry in dictionaries {
            let name = scalar_text(&entry["name"]);
            let label = dictionary_display_label(&name).to_string();
            rows.push((label, text(&entry["path"])));
        }
    }
    if let Some(warnings) = details["warnings"].as_array() {
        for (index, warning) in warnings.iter().enumerate() {
            let kind = scalar_text(&warning["kind"]);
            let code = scalar_text(&warning["code"]);
            let path = scalar_text(&warning["path"]);
            let message = scalar_text(&warning["message"]);
            let label = if code.is_empty() {
                kind
            } else {
                format!("{kind}/{code}")
            };
            let text = if path.is_empty() || path == "null" {
                message
            } else {
                format!("{path}: {message}")
            };
            rows.push((
                format!("Warning {} [{label}]", index + 1),
                CellValue::Text(text),
            ));
        }
    }
    rows.into_iter()
        .map(|(field, value)| vec![CellValue::Text(field), value])
        .collect()
}

fn dataset_rows(datasets: &[Value]) -> Vec<Vec<CellValue>> {
    datasets
        .iter()
        .map(|dataset| {
            vec![
                text(&dataset["filename"]),
                text(&dataset["label"]),
                text(&dataset["path"]),
                number_or_text(&dataset["file_size"]),
                number_or_text(&dataset["record_count"]),
                text(&dataset["domain"]),
                text(&dataset["format"]),
                text(&dataset["sha256"]),
            ]
        })
        .collect()
}

fn issue_summary_rows(entries: &[Value]) -> Vec<Vec<CellValue>> {
    entries
        .iter()
        .map(|entry| {
            vec![
                text(&entry["dataset"]),
                text(&entry["core_id"]),
                text(&entry["message"]),
                number_or_text(&entry["issues"]),
                CellValue::Text(String::new()),
            ]
        })
        .collect()
}

fn rows_summary(rows: &Value) -> String {
    let Some(entries) = rows.as_array() else {
        return String::new();
    };
    const ROW_CAP: usize = 50;
    let mut numbers = entries
        .iter()
        .filter_map(|row| row["row"].as_u64())
        .take(ROW_CAP)
        .map(|row| row.to_string())
        .collect::<Vec<_>>();
    if entries.len() > ROW_CAP {
        numbers.push("...".to_string());
    }
    numbers.join(", ")
}

fn matched_summary(matched: &Value) -> String {
    if matched.is_null() {
        return String::new();
    }
    let mut out = format!("matched: {}", scalar_text(&matched["dataset"]));
    if let Some(row) = matched["row"].as_u64() {
        let _ = write!(out, " row {row}");
    }
    out
}

fn dataset_output_pairs(entry: &Value) -> (String, String) {
    let mut variables = Vec::new();
    let mut values = Vec::new();
    if let Value::Object(map) = &entry["values"] {
        for (key, output) in map {
            variables.push(key.clone());
            let inner = if output.is_object() {
                &output["value"]
            } else {
                output
            };
            values.push(value_text(inner));
        }
    }
    if let Value::Object(map) = &entry["scalar_values"] {
        for (key, value) in map {
            variables.push(key.clone());
            values.push(value_text(value));
        }
    }
    (variables.join(", "), values.join(", "))
}

fn issue_detail_row(entry: &Value) -> Vec<CellValue> {
    let kind = scalar_text(&entry["finding_kind"]);
    let mut row_cell = CellValue::Blank;
    let (mut variables, mut values) = object_key_values(entry.get("values"));
    let mut details_parts: Vec<String> = Vec::new();
    match kind.as_str() {
        "record" => {
            row_cell = entry["row"]
                .as_u64()
                .map_or(CellValue::Blank, |row| CellValue::Number(row as f64));
            let variable_name = scalar_text(&entry["variable_name"]);
            if variables.is_empty() && !variable_name.is_empty() {
                variables = variable_name.clone();
            } else if !variable_name.is_empty() {
                details_parts.push(format!("variable: {variable_name}"));
            }
            let matched = matched_summary(&entry["matched"]);
            if !matched.is_empty() {
                details_parts.push(matched);
            }
        }
        "variable" => {
            let variable_name = scalar_text(&entry["variable_name"]);
            if !variable_name.is_empty() {
                variables = variable_name;
                values = object_key_values(entry.get("values")).1;
            }
            if let Some(order) = entry["variable_order_number"].as_u64() {
                details_parts.push(format!("column order: {order}"));
            }
            if !entry["define_origin"].is_null() {
                details_parts.push(format!(
                    "define_origin: {} / {}",
                    scalar_text(&entry["define_origin"]["item_group_oid"]),
                    scalar_text(&entry["define_origin"]["item_oid"])
                ));
            }
        }
        "dataset" => {
            row_cell = CellValue::Text(rows_summary(&entry["rows"]));
            (variables, values) = dataset_output_pairs(entry);
            let matched_count = entry["matched_rows"].as_array().map_or(0, Vec::len);
            let variable_count = entry["variable_findings"].as_array().map_or(0, Vec::len);
            if matched_count > 0 {
                details_parts.push(format!("matched rows: {matched_count}"));
            }
            if variable_count > 0 {
                details_parts.push(format!("variable findings: {variable_count}"));
            }
        }
        "group" => {
            row_cell = entry["row"]
                .as_u64()
                .map_or(CellValue::Blank, |row| CellValue::Number(row as f64));
            let key = object_key_values(entry.get("key"));
            variables = key.0;
            values = key.1;
            let contributors = entry["contributors"].as_array().map_or(0, Vec::len);
            let variable_contributors = entry["variable_contributors"]
                .as_array()
                .map_or(0, Vec::len);
            details_parts.push(format!(
                "contributors: {contributors}, variable contributors: {variable_contributors}"
            ));
        }
        "define_presence" | "study" => {
            let reason = scalar_text(&entry["reason"]);
            if !reason.is_empty() {
                details_parts.push(format!("reason: {reason}"));
            }
            let targets = match &entry["targets"] {
                Value::Array(items) => items
                    .iter()
                    .map(scalar_text)
                    .filter(|item| !item.is_empty())
                    .collect::<Vec<_>>()
                    .join(", "),
                other => scalar_text(other),
            };
            if !targets.is_empty() {
                details_parts.push(format!("targets: {targets}"));
            }
            let item_group_oid = scalar_text(&entry["item_group_oid"]);
            if !item_group_oid.is_empty() {
                details_parts.push(format!("item_group_oid: {item_group_oid}"));
            }
        }
        _ => {}
    }
    let seq_cell = match &entry["SEQ"] {
        Value::Number(number) => number.as_f64().map_or(CellValue::Blank, CellValue::Number),
        _ => CellValue::Blank,
    };
    vec![
        text(&entry["core_id"]),
        text(&entry["message"]),
        text(&entry["executability"]),
        text(&entry["dataset"]),
        text(&entry["filename"]),
        text(&entry["USUBJID"]),
        row_cell,
        seq_cell,
        CellValue::Text(variables),
        CellValue::Text(values),
        CellValue::Text(details_parts.join("; ")),
    ]
}

fn issue_detail_rows(entries: &[Value]) -> Vec<Vec<CellValue>> {
    entries.iter().map(issue_detail_row).collect()
}

fn diagnostic_text(diagnostic: &Value) -> String {
    if diagnostic.is_null() {
        return String::new();
    }
    let code = scalar_text(&diagnostic["code"]);
    let message = scalar_text(&diagnostic["message"]);
    let mut out = if code.is_empty() {
        message
    } else {
        format!("{code}: {message}")
    };
    let path = scalar_text(&diagnostic["path"]);
    if !path.is_empty() {
        let _ = write!(out, " ({path})");
    }
    out
}

fn rules_report_diagnostic(entry: &Value) -> String {
    let top = diagnostic_text(&entry["diagnostic"]);
    if !top.is_empty() {
        return top;
    }
    let Some(datasets) = entry["dataset_diagnostics"].as_array() else {
        return String::new();
    };
    let Some(first) = datasets.first() else {
        return String::new();
    };
    let dataset = scalar_text(&first["dataset"]);
    let text = diagnostic_text(&first["diagnostic"]);
    if text.is_empty() {
        return String::new();
    }
    let mut out = format!("[{dataset}] {text}");
    if datasets.len() > 1 {
        let _ = write!(out, " (+{} more)", datasets.len() - 1);
    }
    out
}

fn rules_report_rows(entries: &[Value]) -> Vec<Vec<CellValue>> {
    entries
        .iter()
        .map(|entry| {
            vec![
                text(&entry["core_id"]),
                text(&entry["version"]),
                text(&entry["cdisc_rule_id"]),
                text(&entry["fda_rule_id"]),
                text(&entry["message"]),
                text(&entry["status"]),
                CellValue::Text(rules_report_diagnostic(entry)),
            ]
        })
        .collect()
}

fn source_text(source: &Value) -> String {
    match source {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Object(map) => {
            if let Some(name) = map.get("name").and_then(Value::as_str) {
                match map.get("version").and_then(Value::as_str) {
                    Some(version) => format!("{name} {version}"),
                    None => name.to_string(),
                }
            } else {
                serde_json::to_string(source).unwrap_or_default()
            }
        }
        other => scalar_text(other),
    }
}

fn artifact_rows(entries: &[Value]) -> Vec<Vec<CellValue>> {
    entries
        .iter()
        .map(|entry| {
            vec![
                text(&entry["artifact_type"]),
                text(&entry["identifier"]),
                text(&entry["version"]),
                text(&entry["path"]),
                CellValue::Text(source_text(&entry["source"])),
                number_or_text(&entry["file_size"]),
                text(&entry["source_sha256"]),
                text(&entry["definition_sha256"]),
            ]
        })
        .collect()
}

fn write_table(worksheet: &mut Worksheet, table: &SheetTable) -> Result<(), XlsxError> {
    let bold = Format::new().set_bold();
    let mut widths: Vec<usize> = table.headers.iter().map(|header| header.len()).collect();
    for (column, header) in table.headers.iter().enumerate() {
        worksheet.write_string_with_format(0, column as u16, *header, &bold)?;
    }
    for (row_index, row) in table.rows.iter().enumerate() {
        for (column, cell) in row.iter().enumerate() {
            if column < widths.len() {
                widths[column] = widths[column].max(cell.width_len());
            }
            match cell {
                CellValue::Text(text) => {
                    worksheet.write_string(
                        row_index as u32 + 1,
                        column as u16,
                        &truncate_cell(text),
                    )?;
                }
                CellValue::Number(number) => {
                    worksheet.write_number(row_index as u32 + 1, column as u16, *number)?;
                }
                CellValue::Blank => {}
            }
        }
    }
    worksheet.set_freeze_panes(1, 0)?;
    if table.tabular && !table.rows.is_empty() && !table.headers.is_empty() {
        worksheet.autofilter(
            0,
            0,
            table.rows.len() as u32,
            table.headers.len() as u16 - 1,
        )?;
    }
    for (column, width) in widths.iter().enumerate() {
        let cap = if table.sha_columns.contains(&column) {
            66
        } else {
            60
        };
        let width = (*width).clamp(10, cap);
        worksheet.set_column_width(column as u16, width as f64 + 1.0)?;
    }
    Ok(())
}

/// Renders the validation report payload as deterministic `.xlsx` bytes.
pub fn build_validation_report_xlsx_bytes(payload: &Value) -> Result<Vec<u8>, XlsxError> {
    let mut workbook = Workbook::new();
    let epoch = ExcelDateTime::from_ymd(1970, 1, 1)?;
    workbook.set_properties(&DocProperties::new().set_creation_datetime(&epoch));

    let array = |key: &str| payload[key].as_array().cloned().unwrap_or_default();
    let tables = [
        SheetTable {
            name: "Conformance Details",
            headers: vec!["Field", "Value"],
            rows: conformance_rows(&payload["Conformance_Details"]),
            sha_columns: Vec::new(),
            tabular: false,
        },
        SheetTable {
            name: "Dataset Details",
            headers: vec![
                "Filename",
                "Label",
                "Path",
                "File Size",
                "Record Count",
                "Domain",
                "Format",
                "SHA-256",
            ],
            rows: dataset_rows(&array("Dataset_Details")),
            sha_columns: vec![7],
            tabular: true,
        },
        SheetTable {
            name: "Issue Summary",
            headers: vec!["Dataset", "CORE-ID", "Message", "Issues", "Explanation"],
            rows: issue_summary_rows(&array("Issue_Summary")),
            sha_columns: Vec::new(),
            tabular: true,
        },
        SheetTable {
            name: "Issue Details",
            headers: vec![
                "CORE-ID",
                "Message",
                "Executability",
                "Dataset Name",
                "Filename",
                "USUBJID",
                "Record",
                "Sequence",
                "Variable(s)",
                "Value(s)",
                "Details",
            ],
            rows: issue_detail_rows(&array("Issue_Details")),
            sha_columns: Vec::new(),
            tabular: true,
        },
        SheetTable {
            name: "Rules Report",
            headers: vec![
                "CORE-ID",
                "Version",
                "CDISC RuleID",
                "FDA RuleID",
                "Message",
                "Status",
                "Reason / Diagnostic",
            ],
            rows: rules_report_rows(&array("Rules_Report")),
            sha_columns: Vec::new(),
            tabular: true,
        },
        SheetTable {
            name: "Artifact Hashes",
            headers: vec![
                "Artifact Type",
                "Identifier",
                "Version",
                "Path",
                "Source",
                "File Size",
                "Source SHA-256",
                "Definition SHA-256",
            ],
            rows: artifact_rows(&array("Artifact_Hashes")),
            sha_columns: vec![6, 7],
            tabular: true,
        },
    ];
    for table in &tables {
        let worksheet = workbook.add_worksheet();
        worksheet.set_name(table.name)?;
        write_table(worksheet, table)?;
    }
    workbook.save_to_buffer()
}

/// Writes the validation report payload as a deterministic `.xlsx` workbook.
pub fn write_validation_report_xlsx(payload: &Value, path: &Path) -> Result<(), XlsxError> {
    let bytes = build_validation_report_xlsx_bytes(payload)?;
    std::fs::write(path, bytes).map_err(|error| XlsxError::IoError(error))
}

#[cfg(test)]
#[path = "xlsx_tests.rs"]
mod tests;

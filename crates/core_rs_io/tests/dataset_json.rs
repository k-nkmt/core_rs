use arrow_array::{
    Array, BooleanArray, Decimal128Array, Float32Array, Float64Array, Int64Array, StringArray,
};
use arrow_schema::DataType;
use core_rs::{Budget, DatasetEntry, domain_table};
use core_rs_io::{
    DatasetFormat, DatasetReadOptions, read_dataset_json_bytes,
    read_dataset_json_bytes_with_options, read_dataset_json_header_bytes, read_dsjc_bytes,
    read_dsjc_bytes_with_limit, read_dsjc_bytes_with_options, read_dsjc_header_bytes_with_limit,
    read_ndjson_bytes, read_ndjson_bytes_with_options, read_ndjson_header_bytes,
};
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use std::io::Write;

fn columns() -> Value {
    json!([
        {"itemOID":"IT.I","name":"I","label":"Integer","dataType":"integer"},
        {"itemOID":"IT.F","name":"F","label":"Float","dataType":"float"},
        {"itemOID":"IT.D","name":"D","label":"Double","dataType":"double"},
        {"itemOID":"IT.DEC","name":"DEC","label":"Decimal","dataType":"decimal","targetDataType":"decimal"},
        {"itemOID":"IT.B","name":"B","label":"Boolean","dataType":"boolean"},
        {"itemOID":"IT.S","name":"S","label":"String","dataType":"string","length":20},
        {"itemOID":"IT.DT","name":"DT","label":"Date","dataType":"date","targetDataType":"integer","length":10},
        {"itemOID":"IT.TM","name":"TM","label":"Time","dataType":"time"},
        {"itemOID":"IT.U","name":"U","label":"URI","dataType":"URI"}
    ])
}

fn rows() -> Value {
    json!([
        [
            1,
            1.5,
            2.5,
            "1.2300",
            true,
            "",
            "2024-01-02",
            "12:34:56",
            "https://example.org"
        ],
        [null, null, null, "-.5", null, null, "2024-01-03", null, ""]
    ])
}

fn v11_document() -> Value {
    json!({
        "datasetJSONCreationDateTime":"2024-01-01T00:00:00",
        "datasetJSONVersion":"1.1.0",
        "studyOID":"STUDY.1",
        "metaDataRef":"define.xml",
        "itemGroupOID":"IG.DM",
        "records":2,
        "name":"DM",
        "label":"Demographics",
        "columns":columns(),
        "rows":rows()
    })
}

fn v11_ndjson() -> Vec<u8> {
    let mut document = v11_document();
    let rows = document.as_object_mut().unwrap().remove("rows").unwrap();
    let mut text = serde_json::to_string(&document).unwrap();
    for row in rows.as_array().unwrap() {
        text.push('\n');
        text.push_str(&serde_json::to_string(row).unwrap());
    }
    text.push('\n');
    text.into_bytes()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn decimal_column(batch: &arrow_array::RecordBatch, index: usize) -> &Decimal128Array {
    batch
        .column(index)
        .as_any()
        .downcast_ref::<Decimal128Array>()
        .unwrap()
}

fn string_column(batch: &arrow_array::RecordBatch, index: usize) -> &StringArray {
    batch
        .column(index)
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap()
}

#[test]
fn reads_v11_all_types_and_preserves_null_empty_target_and_decimal_scale() {
    let bytes = serde_json::to_vec(&v11_document()).unwrap();
    let read = read_dataset_json_bytes(&bytes, None).unwrap();
    assert_eq!(read.metadata.format, DatasetFormat::DatasetJsonV1_1);
    assert_eq!(read.metadata.dataset_name, "DM");
    assert_eq!(read.metadata.dataset_label.as_deref(), Some("Demographics"));
    assert_eq!(read.metadata.item_group_oid.as_deref(), Some("IG.DM"));
    assert_eq!(read.metadata.study_oid.as_deref(), Some("STUDY.1"));
    assert_eq!(read.metadata.metadata_ref.as_deref(), Some("define.xml"));
    assert_eq!(read.metadata.records, Some(2));
    assert_eq!(read.row_count, 2);
    assert_eq!(read.metadata.file_size as usize, bytes.len());

    let schema = read.schema.as_ref();
    assert_eq!(schema.metadata().get("itemGroupOID").unwrap(), "IG.DM");
    assert_eq!(schema.metadata().get("studyOID").unwrap(), "STUDY.1");
    assert_eq!(schema.metadata().get("metaDataRef").unwrap(), "define.xml");
    assert_eq!(schema.field(0).data_type(), &DataType::Int64);
    assert_eq!(schema.field(1).data_type(), &DataType::Float32);
    assert_eq!(schema.field(2).data_type(), &DataType::Float64);
    assert_eq!(schema.field(3).data_type(), &DataType::Decimal128(38, 4));
    assert_eq!(schema.field(4).data_type(), &DataType::Boolean);
    assert_eq!(schema.field(5).data_type(), &DataType::Utf8);
    assert_eq!(
        schema.field(6).metadata().get("targetDataType").unwrap(),
        "integer"
    );
    assert_eq!(schema.field(5).metadata().get("length").unwrap(), "20");
    assert!(schema.fields().iter().all(|field| field.is_nullable()));

    let batch = &read.batches[0];
    assert_eq!(
        batch
            .column(0)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap()
            .value(0),
        1
    );
    assert!(batch.column(0).is_null(1));
    assert_eq!(
        batch
            .column(1)
            .as_any()
            .downcast_ref::<Float32Array>()
            .unwrap()
            .value(0),
        1.5
    );
    assert_eq!(
        batch
            .column(2)
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap()
            .value(0),
        2.5
    );
    let decimal = decimal_column(batch, 3);
    assert_eq!(decimal.value(0), 12300);
    assert_eq!(decimal.value(1), -5000);
    assert!(
        batch
            .column(4)
            .as_any()
            .downcast_ref::<BooleanArray>()
            .unwrap()
            .value(0)
    );
    assert!(batch.column(4).is_null(1));
    let strings = string_column(batch, 5);
    assert!(strings.is_null(0));
    assert!(strings.is_null(1));
    assert_eq!(string_column(batch, 6).value(0), "2024-01-02");
    assert!(string_column(batch, 8).is_null(1));
}

#[test]
fn empty_to_null_false_preserves_string_empty_and_rejects_decimal_empty() {
    let bytes = serde_json::to_vec(&v11_document()).unwrap();
    let options = DatasetReadOptions {
        empty_to_null: false,
    };
    let read = read_dataset_json_bytes_with_options(&bytes, None, &options).unwrap();
    let batch = &read.batches[0];
    let strings = string_column(batch, 5);
    assert_eq!(strings.value(0), "");
    assert!(!strings.is_null(0));
    assert!(strings.is_null(1));
    assert_eq!(string_column(batch, 8).value(1), "");

    let document = json!({
        "datasetJSONVersion":"1.1","records":2,"name":"D",
        "columns":[{"name":"DEC","dataType":"decimal"}],
        "rows":[[""],["1.5"]]
    });
    let bytes = document.to_string().into_bytes();
    let default_read = read_dataset_json_bytes(&bytes, None).unwrap();
    assert!(default_read.batches[0].column(0).is_null(0));
    let error = read_dataset_json_bytes_with_options(&bytes, None, &options).unwrap_err();
    assert!(error.message.contains("invalid decimal string"));

    let whitespace = json!({
        "datasetJSONVersion":"1.1","records":1,"name":"D",
        "columns":[{"name":"S","dataType":"string"}],
        "rows":[[" "]]
    });
    let read = read_dataset_json_bytes(whitespace.to_string().as_bytes(), None).unwrap();
    assert_eq!(string_column(&read.batches[0], 0).value(0), " ");
    assert!(!string_column(&read.batches[0], 0).is_null(0));
}

#[test]
fn same_v11_dataset_matches_across_json_ndjson_and_dsjc() {
    let json_bytes = serde_json::to_vec(&v11_document()).unwrap();
    let ndjson_bytes = v11_ndjson();
    let dsjc_bytes = gzip(&ndjson_bytes);
    let json = read_dataset_json_bytes(&json_bytes, None).unwrap();
    let ndjson = read_ndjson_bytes(&ndjson_bytes, None).unwrap();
    let dsjc = read_dsjc_bytes(&dsjc_bytes, None).unwrap();
    assert_eq!(ndjson.metadata.format, DatasetFormat::DatasetJsonV1_1Ndjson);
    assert_eq!(
        dsjc.metadata.format,
        DatasetFormat::DatasetJsonV1_1GzipNdjson
    );
    assert_eq!(dsjc.metadata.file_size as usize, dsjc_bytes.len());
    assert_eq!(json.schema.fields(), ndjson.schema.fields());
    assert_eq!(json.schema.fields(), dsjc.schema.fields());
    for key in ["name", "label", "itemGroupOID", "studyOID", "metaDataRef"] {
        assert_eq!(
            json.schema.metadata().get(key),
            ndjson.schema.metadata().get(key)
        );
        assert_eq!(
            json.schema.metadata().get(key),
            dsjc.schema.metadata().get(key)
        );
    }
    assert_eq!(
        format!("{:?}", json.batches[0].columns()),
        format!("{:?}", ndjson.batches[0].columns())
    );
    assert_eq!(
        format!("{:?}", json.batches[0].columns()),
        format!("{:?}", dsjc.batches[0].columns())
    );
}

#[test]
fn empty_to_null_option_applies_to_ndjson_and_dsjc() {
    let options = DatasetReadOptions {
        empty_to_null: false,
    };
    let ndjson = v11_ndjson();
    let read = read_ndjson_bytes_with_options(&ndjson, None, &options).unwrap();
    assert_eq!(string_column(&read.batches[0], 5).value(0), "");

    let dsjc = gzip(&ndjson);
    let read = read_dsjc_bytes_with_options(&dsjc, None, &options).unwrap();
    assert_eq!(string_column(&read.batches[0], 5).value(0), "");
    let default_read = read_dsjc_bytes(&dsjc, None).unwrap();
    assert!(string_column(&default_read.batches[0], 5).is_null(0));
}

#[test]
fn reads_v10_clinical_and_reference_data_and_strips_itemgroupdataseq() {
    let make = |container: &str| {
        json!({
            "datasetJSONVersion":"1.0.0",
            container: {
                "studyOID":"STUDY.1",
                "metaDataRef":"define.xml",
                "itemGroupData": {
                    "IG.DM": {
                        "records":2,
                        "name":"DM",
                        "label":"Demographics",
                        "items":[
                            {"OID":"ITEMGROUPDATASEQ","name":"ITEMGROUPDATASEQ","type":"integer"},
                            {"OID":"IT.DM.STUDYID","name":"STUDYID","label":"Study Identifier","type":"string","length":12},
                            {"OID":"IT.DM.AGE","name":"AGE","label":"Age","type":"integer"}
                        ],
                        "itemData":[[1,"CDISC",56],[2,null,null]]
                    }
                }
            }
        })
    };
    for container in ["clinicalData", "referenceData"] {
        let bytes = serde_json::to_vec(&make(container)).unwrap();
        let read = read_dataset_json_bytes(&bytes, None).unwrap();
        assert_eq!(read.metadata.format, DatasetFormat::DatasetJsonV1_0);
        assert_eq!(read.metadata.item_group_oid.as_deref(), Some("IG.DM"));
        assert_eq!(read.metadata.study_oid.as_deref(), Some("STUDY.1"));
        assert_eq!(read.metadata.metadata_ref.as_deref(), Some("define.xml"));
        assert_eq!(read.schema.fields().len(), 2);
        assert_eq!(read.schema.field(0).name(), "STUDYID");
        assert_eq!(read.schema.field(0).metadata().get("length").unwrap(), "12");
        assert_eq!(string_column(&read.batches[0], 0).value(0), "CDISC");
        assert!(string_column(&read.batches[0], 0).is_null(1));
        assert_eq!(read.batches[0].num_rows(), 2);
    }
}

#[test]
fn rejects_v10_zero_or_multiple_item_groups() {
    let zero = json!({"datasetJSONVersion":"1.0","clinicalData":{"itemGroupData":{}}});
    let error = read_dataset_json_bytes(zero.to_string().as_bytes(), None).unwrap_err();
    assert!(error.message.contains("no clinicalData or referenceData"));

    let multiple = json!({"datasetJSONVersion":"1.0","clinicalData":{"itemGroupData":{"IG.A":{"records":0,"name":"A","items":[],"itemData":[]},"IG.B":{"records":0,"name":"B","items":[],"itemData":[]}}}});
    let error = read_dataset_json_bytes(multiple.to_string().as_bytes(), None).unwrap_err();
    assert!(error.message.contains("exactly one item group"));
}

#[test]
fn typed_zero_row_json_has_one_empty_batch_accepted_by_core_rs() {
    let mut document = v11_document();
    let object = document.as_object_mut().unwrap();
    object.insert("records".into(), json!(0));
    object.remove("rows");
    let read = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap();
    assert_eq!(read.row_count, 0);
    assert_eq!(read.batches.len(), 1);
    assert_eq!(read.batches[0].num_rows(), 0);
    assert_eq!(
        read.schema.field(3).data_type(),
        &DataType::Decimal128(38, 0)
    );
    let entry = DatasetEntry::new("dm")
        .with_schema(&read.schema)
        .with_domain("DM")
        .with_class("FINDINGS");
    domain_table(
        &[(&entry, read.batches.as_slice())],
        Some("DM"),
        Some("FINDINGS"),
        &Budget::default(),
    )
    .unwrap();
}

#[test]
fn all_null_decimal_uses_valid_decimal128_38_0() {
    let document = json!({
        "datasetJSONVersion":"1.1","records":2,"name":"D","columns":[{"name":"DEC","dataType":"decimal"}],
        "rows":[[null],[null]]
    });
    let read = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap();
    assert_eq!(
        read.schema.field(0).data_type(),
        &DataType::Decimal128(38, 0)
    );
    assert!(read.batches[0].column(0).is_null(0));
}

#[test]
fn header_reads_match_full_schema_and_do_not_require_rows() {
    let bytes = serde_json::to_vec(&v11_document()).unwrap();
    let full = read_dataset_json_bytes(&bytes, None).unwrap();
    let header = read_dataset_json_header_bytes(&bytes, None).unwrap();
    assert_eq!(header.schema.fields().len(), full.schema.fields().len());
    for index in [0, 1, 2, 4, 5, 6, 7, 8] {
        assert_eq!(header.schema.field(index), full.schema.field(index));
    }
    assert_eq!(
        header.schema.field(3).data_type(),
        &DataType::Decimal128(38, 0)
    );
    assert_eq!(header.metadata.records, Some(2));

    let ndjson = v11_ndjson();
    let ndjson_header = read_ndjson_header_bytes(&ndjson, None).unwrap();
    assert_eq!(
        ndjson_header.schema.fields().len(),
        full.schema.fields().len()
    );
    assert_eq!(
        ndjson_header.schema.field(3).data_type(),
        &DataType::Decimal128(38, 0)
    );
    assert_eq!(ndjson_header.metadata.records, Some(2));

    let dsjc = gzip(&ndjson);
    let dsjc_header = read_dsjc_header_bytes_with_limit(&dsjc, None, 1024 * 1024).unwrap();
    assert_eq!(
        dsjc_header.schema.fields().len(),
        full.schema.fields().len()
    );
    assert_eq!(
        dsjc_header.schema.field(3).data_type(),
        &DataType::Decimal128(38, 0)
    );
    assert_eq!(dsjc_header.metadata.file_size as usize, dsjc.len());
}

#[test]
fn diagnoses_count_width_type_decimal_and_version_errors() {
    let mut document = v11_document();
    document
        .as_object_mut()
        .unwrap()
        .insert("records".into(), json!(3));
    let error = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap_err();
    assert!(error.message.contains("records is 3"));

    let mut document = v11_document();
    document.as_object_mut().unwrap().get_mut("rows").unwrap()[0] = json!([1]);
    let error = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap_err();
    assert!(error.message.contains("has width 1"));
    assert_eq!(error.location.row, Some(1));

    let mut document = v11_document();
    document.as_object_mut().unwrap().get_mut("rows").unwrap()[0][0] = json!("1");
    let error = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap_err();
    assert!(error.message.contains("integer column"));
    assert_eq!(error.location.row, Some(1));
    assert_eq!(error.location.column.as_deref(), Some("I"));

    let mut document = v11_document();
    document.as_object_mut().unwrap().get_mut("rows").unwrap()[0][0] = json!(1.5);
    let error = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap_err();
    assert!(error.message.contains("i64 integer"));

    let mut document = v11_document();
    document.as_object_mut().unwrap().get_mut("rows").unwrap()[0][3] = json!(1.25);
    let error = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap_err();
    assert!(error.message.contains("JSON string"));
    assert_eq!(error.location.column.as_deref(), Some("DEC"));

    let overflow = json!({"datasetJSONVersion":"1.1","records":1,"name":"D","columns":[{"name":"DEC","dataType":"decimal"}],"rows":[["123456789012345678901234567890123456789"]]});
    let error = read_dataset_json_bytes(overflow.to_string().as_bytes(), None).unwrap_err();
    assert!(error.message.contains("precision 38"));
    assert_eq!(error.location.row, Some(1));
    assert_eq!(error.location.column.as_deref(), Some("DEC"));

    let bad_type = json!({"datasetJSONVersion":"1.1","records":0,"name":"D","columns":[{"name":"X","dataType":"object"}],"rows":[]});
    let error = read_dataset_json_bytes(bad_type.to_string().as_bytes(), None).unwrap_err();
    assert!(error.message.contains("unsupported Dataset-JSON dataType"));
    assert_eq!(error.location.column.as_deref(), Some("X"));

    let unknown = json!({"datasetJSONVersion":"2.0","records":0,"name":"D","columns":[],"rows":[]});
    let error = read_dataset_json_bytes(unknown.to_string().as_bytes(), None).unwrap_err();
    assert!(
        error
            .message
            .contains("unknown or missing datasetJSONVersion")
    );
}

#[test]
fn ndjson_errors_carry_line_row_and_column() {
    let mut ndjson = v11_ndjson();
    ndjson.extend(b"not-json\n");
    let error = read_ndjson_bytes(&ndjson, None).unwrap_err();
    assert!(error.message.contains("invalid NDJSON data row"));
    assert_eq!(error.location.line, Some(4));
    assert_eq!(error.location.row, Some(3));

    let mut document = v11_document();
    document.as_object_mut().unwrap().get_mut("rows").unwrap()[0][0] = json!("bad");
    let rows = document.as_object_mut().unwrap().remove("rows").unwrap();
    let mut text = serde_json::to_string(&document).unwrap();
    for row in rows.as_array().unwrap() {
        text.push('\n');
        text.push_str(&serde_json::to_string(row).unwrap());
    }
    let error = read_ndjson_bytes(text.as_bytes(), None).unwrap_err();
    assert!(error.message.contains("integer column"));
    assert_eq!(error.location.line, Some(2));
    assert_eq!(error.location.row, Some(1));
    assert_eq!(error.location.column.as_deref(), Some("I"));
}

#[test]
fn dsjc_rejects_corrupt_truncated_and_oversized_streams() {
    let compressed = gzip(&v11_ndjson());
    let error = read_dsjc_bytes(b"not a gzip stream", None).unwrap_err();
    assert_eq!(error.format, Some(DatasetFormat::DatasetJsonV1_1GzipNdjson));
    assert!(error.message.contains("gzip"));

    let truncated = &compressed[..compressed.len() - 3];
    let error = read_dsjc_bytes(truncated, None).unwrap_err();
    assert!(
        error.message.contains("gzip")
            || error.message.contains("NDJSON")
            || error.message.contains("records")
    );

    let error = read_dsjc_bytes_with_limit(&compressed, None, 10).unwrap_err();
    assert!(error.message.contains("10 byte limit"));

    let decompressed = v11_ndjson();
    let exact = read_dsjc_bytes_with_limit(&compressed, None, decompressed.len()).unwrap();
    assert_eq!(exact.row_count, 2);
}

#[test]
fn v10_header_does_not_require_itemdata_rows() {
    let document = json!({
        "datasetJSONVersion":"1.0",
        "clinicalData":{"itemGroupData":{"IG.DM":{"records":2,"name":"DM","items":[
            {"OID":"ITEMGROUPDATASEQ","name":"ITEMGROUPDATASEQ","type":"integer"},
            {"OID":"IT.DM.STUDYID","name":"STUDYID","type":"string"}
        ],"itemData":"malformed"}}}
    });
    let header = read_dataset_json_header_bytes(document.to_string().as_bytes(), None).unwrap();
    assert_eq!(header.metadata.format, DatasetFormat::DatasetJsonV1_0);
    assert_eq!(header.schema.fields().len(), 1);
    assert_eq!(header.schema.field(0).name(), "STUDYID");
    assert_eq!(header.metadata.records, Some(2));
}

#[test]
fn rejects_non_fixed_decimal_syntax_and_float_overflow() {
    for bad in ["1e2", " 1.0", "1.0 ", "NaN", "1.", "."] {
        let document = json!({"datasetJSONVersion":"1.1","records":1,"name":"D","columns":[{"name":"DEC","dataType":"decimal"}],"rows":[[bad]]});
        let error = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap_err();
        assert!(
            error.message.contains("invalid decimal"),
            "{bad}: {}",
            error.message
        );
        assert_eq!(error.location.row, Some(1));
    }

    let document = json!({"datasetJSONVersion":"1.1","records":1,"name":"D","columns":[{"name":"F","dataType":"float"}],"rows":[[3.5e38]]});
    let error = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap_err();
    assert!(error.message.contains("f32"));
    assert_eq!(error.location.column.as_deref(), Some("F"));
}

#[test]
fn ndjson_rejects_empty_interior_lines() {
    let mut text = String::from_utf8(v11_ndjson()).unwrap();
    text.push('\n');
    let error = read_ndjson_bytes(text.as_bytes(), None).unwrap_err();
    assert!(error.message.contains("empty NDJSON data line"));
    assert_eq!(error.location.line, Some(4));
    assert_eq!(error.location.row, Some(3));
}

#[test]
fn file_dispatchers_read_json_ndjson_and_dsjc_case_insensitively() {
    let dir = std::env::temp_dir();
    let unique = format!("core-rs-io-json-{}", std::process::id());
    let json_path = dir.join(format!("{unique}.JSON"));
    let ndjson_path = dir.join(format!("{unique}.NDJSON"));
    let dsjc_path = dir.join(format!("{unique}.DSJC"));
    std::fs::write(&json_path, serde_json::to_vec(&v11_document()).unwrap()).unwrap();
    std::fs::write(&ndjson_path, v11_ndjson()).unwrap();
    std::fs::write(&dsjc_path, gzip(&v11_ndjson())).unwrap();
    let json = core_rs_io::read_dataset(&json_path).unwrap();
    let ndjson = core_rs_io::read_dataset(&ndjson_path).unwrap();
    let dsjc = core_rs_io::read_dataset(&dsjc_path).unwrap();
    let json_header = core_rs_io::read_dataset_header(&json_path).unwrap();
    std::fs::remove_file(&json_path).unwrap();
    std::fs::remove_file(&ndjson_path).unwrap();
    std::fs::remove_file(&dsjc_path).unwrap();
    assert_eq!(json.metadata.format, DatasetFormat::DatasetJsonV1_1);
    assert_eq!(ndjson.metadata.format, DatasetFormat::DatasetJsonV1_1Ndjson);
    assert_eq!(
        dsjc.metadata.format,
        DatasetFormat::DatasetJsonV1_1GzipNdjson
    );
    assert_eq!(
        json.metadata.file_name.as_deref(),
        json_path.file_name().and_then(|name| name.to_str())
    );
    assert_eq!(json_header.metadata.records, Some(2));
}

#[test]
fn dsjc_rejects_trailing_garbage_and_accepts_multi_member_gzip() {
    let compressed = gzip(&v11_ndjson());
    let mut corrupted = compressed.clone();
    corrupted.extend(b"garbage");
    let error = read_dsjc_bytes(&corrupted, None).unwrap_err();
    assert!(error.message.contains("gzip"));

    let ndjson = v11_ndjson();
    let split = ndjson.iter().position(|byte| *byte == b'\n').unwrap() + 1;
    let mut multi = gzip(&ndjson[..split]);
    multi.extend(gzip(&ndjson[split..]));
    let read = read_dsjc_bytes(&multi, None).unwrap();
    assert_eq!(read.row_count, 2);
}

#[test]
fn ndjson_header_only_does_not_decode_later_rows() {
    let mut bytes = v11_ndjson();
    bytes.extend([0xff, b'\n']);
    let error = read_ndjson_bytes(&bytes, None).unwrap_err();
    assert!(error.message.contains("invalid UTF-8"));
    let header = read_ndjson_header_bytes(&bytes, None).unwrap();
    assert_eq!(header.metadata.dataset_name, "DM");
}

#[test]
fn decimal_preserves_exact_combined_scale_and_boundaries() {
    let document = json!({
        "datasetJSONVersion":"1.1","records":5,"name":"D",
        "columns":[{"name":"DEC","dataType":"decimal"}],
        "rows":[
            ["99999999999999999999999999999999999999"],
            ["0.00000000000000000000000000000000000001"],
            [null],
            ["+00012.3400"],
            ["-.5"]
        ]
    });
    let error = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap_err();
    assert!(error.message.contains("precision 38"));

    let document = json!({
        "datasetJSONVersion":"1.1","records":3,"name":"D",
        "columns":[{"name":"DEC","dataType":"decimal"}],
        "rows":[["1.2300"],["2"],["-.5"]]
    });
    let read = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap();
    assert_eq!(
        read.schema.field(0).data_type(),
        &DataType::Decimal128(38, 4)
    );
    let decimal = decimal_column(&read.batches[0], 0);
    assert_eq!(decimal.value(0), 12300);
    assert_eq!(decimal.value(1), 20000);
    assert_eq!(decimal.value(2), -5000);

    let document = json!({
        "datasetJSONVersion":"1.1","records":1,"name":"D",
        "columns":[{"name":"DEC","dataType":"decimal"}],
        "rows":[["0.00000000000000000000000000000000000001"]]
    });
    let read = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap();
    assert_eq!(
        read.schema.field(0).data_type(),
        &DataType::Decimal128(38, 38)
    );
    assert_eq!(decimal_column(&read.batches[0], 0).value(0), 1);
}

#[test]
fn decimal_accepts_valid_integer_thousands_separators() {
    let document = json!({
        "datasetJSONVersion":"1.1","records":4,"name":"D",
        "columns":[{"name":"DEC","dataType":"decimal"}],
        "rows":[["1,234.50"],["-1,000,000"],["+12,345.678"],["42"]]
    });
    let read = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap();
    assert_eq!(
        read.schema.field(0).data_type(),
        &DataType::Decimal128(38, 3)
    );
    let decimal = decimal_column(&read.batches[0], 0);
    assert_eq!(decimal.value(0), 1_234_500);
    assert_eq!(decimal.value(1), -1_000_000_000);
    assert_eq!(decimal.value(2), 12_345_678);
    assert_eq!(decimal.value(3), 42_000);
}

#[test]
fn decimal_rejects_malformed_thousands_separators() {
    for value in [
        ",123", "123,", "1,,234", "12,34", "1,2345", "1.234,5", "1.2,3",
    ] {
        let document = json!({
            "datasetJSONVersion":"1.1","records":1,"name":"D",
            "columns":[{"name":"DEC","dataType":"decimal"}],
            "rows":[[value]]
        });
        let error = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap_err();
        assert!(
            error.message.contains("invalid decimal string"),
            "{value}: {}",
            error.message
        );
    }
}

#[test]
fn typed_zero_row_ndjson_and_dsjc_have_one_empty_batch() {
    let mut document = v11_document();
    let object = document.as_object_mut().unwrap();
    object.insert("records".into(), json!(0));
    object.remove("rows");
    let ndjson = serde_json::to_vec(&document).unwrap();
    for format in [true, false] {
        let read = if format {
            read_ndjson_bytes(&ndjson, None).unwrap()
        } else {
            read_dsjc_bytes(&gzip(&ndjson), None).unwrap()
        };
        assert_eq!(read.row_count, 0);
        assert_eq!(read.batches.len(), 1);
        assert_eq!(read.batches[0].num_rows(), 0);
        assert_eq!(
            read.schema.field(3).data_type(),
            &DataType::Decimal128(38, 0)
        );
    }
}

#[test]
fn rejects_version_prefix_lookalikes() {
    for version in ["1.10", "1.00"] {
        let document =
            json!({"datasetJSONVersion":version,"records":0,"name":"D","columns":[],"rows":[]});
        let error = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap_err();
        assert!(
            error
                .message
                .contains("unknown or missing datasetJSONVersion"),
            "{version}"
        );
    }
}

#[test]
fn ndjson_record_count_mismatch_is_metadata_line_error() {
    let mut document = v11_document();
    document
        .as_object_mut()
        .unwrap()
        .insert("records".into(), json!(3));
    let rows = document.as_object_mut().unwrap().remove("rows").unwrap();
    let mut text = serde_json::to_string(&document).unwrap();
    for row in rows.as_array().unwrap() {
        text.push('\n');
        text.push_str(&serde_json::to_string(row).unwrap());
    }
    let error = read_ndjson_bytes(text.as_bytes(), None).unwrap_err();
    assert!(error.message.contains("records is 3"));
    assert_eq!(error.location.line, Some(1));
}

#[test]
fn dsjc_header_limit_only_needs_the_metadata_line() {
    let ndjson = v11_ndjson();
    let first_line_len = ndjson.iter().position(|byte| *byte == b'\n').unwrap() + 1;
    let compressed = gzip(&ndjson);
    let header = read_dsjc_header_bytes_with_limit(&compressed, None, first_line_len).unwrap();
    assert_eq!(header.metadata.dataset_name, "DM");
    let error =
        read_dsjc_header_bytes_with_limit(&compressed, None, first_line_len - 1).unwrap_err();
    assert!(error.message.contains("byte limit"));
}

#[test]
fn unknown_version_has_no_inferred_format() {
    let document =
        json!({"datasetJSONVersion":"2.0","records":0,"name":"D","columns":[],"rows":[]});
    let error = read_dataset_json_bytes(document.to_string().as_bytes(), None).unwrap_err();
    assert_eq!(error.format, None);
}

fn write_temp(file_name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "core-rs-io-test-{}-{file_name}",
        std::process::id()
    ));
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn full_reads_populate_sha256_and_header_reads_leave_it_none() {
    use core_rs_io::{
        read_dataset_header, read_dataset_json_file, read_dataset_json_header_file, read_dsjc_file,
        read_dsjc_header_bytes, read_dsjc_header_file, read_ndjson_file, read_ndjson_header_file,
    };

    let json_bytes = serde_json::to_vec(&v11_document()).unwrap();
    let ndjson_bytes = v11_ndjson();
    let dsjc_bytes = gzip(&ndjson_bytes);

    // Bytes entry points hash exactly the input buffer.
    let json = read_dataset_json_bytes(&json_bytes, None).unwrap();
    assert_eq!(
        json.metadata.sha256.as_deref(),
        Some(core_rs::digest::sha256_hex(&json_bytes).as_str())
    );
    let ndjson = read_ndjson_bytes(&ndjson_bytes, None).unwrap();
    assert_eq!(
        ndjson.metadata.sha256.as_deref(),
        Some(core_rs::digest::sha256_hex(&ndjson_bytes).as_str())
    );
    let dsjc = read_dsjc_bytes(&dsjc_bytes, None).unwrap();
    // `.dsjc` hashes the compressed input, not the decompressed NDJSON.
    assert_eq!(
        dsjc.metadata.sha256.as_deref(),
        Some(core_rs::digest::sha256_hex(&dsjc_bytes).as_str())
    );
    assert_ne!(
        dsjc.metadata.sha256.as_deref(),
        Some(core_rs::digest::sha256_hex(&ndjson_bytes).as_str())
    );

    // File entry points hash the file on disk exactly like `shasum -a 256`.
    let json_path = write_temp("sha.json", &json_bytes);
    let ndjson_path = write_temp("sha.ndjson", &ndjson_bytes);
    let dsjc_path = write_temp("sha.dsjc", &dsjc_bytes);
    for (path, bytes) in [
        (&json_path, &json_bytes),
        (&ndjson_path, &ndjson_bytes),
        (&dsjc_path, &dsjc_bytes),
    ] {
        let read = core_rs_io::read_dataset(path).unwrap();
        assert_eq!(
            read.metadata.sha256.as_deref(),
            Some(core_rs::digest::sha256_hex(bytes).as_str()),
            "{path:?}"
        );
        assert_eq!(
            read.metadata.sha256.as_deref(),
            Some(core_rs::digest::sha256_file(path).unwrap().as_str()),
            "{path:?}"
        );
    }
    assert_eq!(
        read_dataset_json_file(&json_path).unwrap().metadata.sha256,
        json.metadata.sha256
    );
    assert_eq!(
        read_ndjson_file(&ndjson_path).unwrap().metadata.sha256,
        ndjson.metadata.sha256
    );
    assert_eq!(
        read_dsjc_file(&dsjc_path).unwrap().metadata.sha256,
        dsjc.metadata.sha256
    );

    // Flipping one byte inside the dataset label changes the digest.
    let mut mutated = json_bytes.clone();
    let needle = b"Demographics";
    let position = mutated
        .windows(needle.len())
        .position(|window| window == needle)
        .unwrap();
    mutated[position] = b'E';
    let changed = read_dataset_json_bytes(&mutated, None).unwrap();
    assert_ne!(changed.metadata.sha256, json.metadata.sha256);

    // Header-only reads never hash.
    assert_eq!(
        read_dataset_json_header_bytes(&json_bytes, None)
            .unwrap()
            .metadata
            .sha256,
        None
    );
    assert_eq!(
        read_ndjson_header_bytes(&ndjson_bytes, None)
            .unwrap()
            .metadata
            .sha256,
        None
    );
    assert_eq!(
        read_dsjc_header_bytes(&dsjc_bytes, None)
            .unwrap()
            .metadata
            .sha256,
        None
    );
    assert_eq!(
        read_dataset_json_header_file(&json_path)
            .unwrap()
            .metadata
            .sha256,
        None
    );
    assert_eq!(
        read_ndjson_header_file(&ndjson_path)
            .unwrap()
            .metadata
            .sha256,
        None
    );
    assert_eq!(
        read_dsjc_header_file(&dsjc_path).unwrap().metadata.sha256,
        None
    );
    for path in [&json_path, &ndjson_path, &dsjc_path] {
        assert_eq!(
            read_dataset_header(path).unwrap().metadata.sha256,
            None,
            "{path:?}"
        );
    }
    for path in [&json_path, &ndjson_path, &dsjc_path] {
        std::fs::remove_file(path).unwrap();
    }
}

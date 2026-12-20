use arrow_array::{Array, Float64Array, StringArray};
use arrow_schema::DataType;
use core_rs::{Budget, DatasetEntry, domain_table};
use core_rs_io::{
    DatasetFormat, read_dataset, read_dataset_header, read_xpt_bytes, read_xpt_file,
    read_xpt_header_bytes, read_xpt_header_file,
};
use std::path::Path;

const OBS_HEADER: &[u8; 80] =
    b"HEADER RECORD*******OBS     HEADER RECORD!!!!!!!000000000000000000000000000000  ";

#[derive(Clone)]
struct Column {
    name: String,
    label: String,
    numeric: bool,
    length: usize,
}

impl Column {
    fn numeric(name: &str, label: &str, length: usize) -> Self {
        Self {
            name: name.to_string(),
            label: label.to_string(),
            numeric: true,
            length,
        }
    }

    fn character(name: &str, label: &str, length: usize) -> Self {
        Self {
            name: name.to_string(),
            label: label.to_string(),
            numeric: false,
            length,
        }
    }
}

#[derive(Clone, Copy)]
enum Cell {
    Ibm(u64),
    Missing(u8),
    Char(&'static str),
}

fn fixed(text: &str, len: usize) -> Vec<u8> {
    assert!(text.len() <= len, "{text:?} does not fit in {len} bytes");
    let mut bytes = text.as_bytes().to_vec();
    bytes.resize(len, b' ');
    bytes
}

fn push_exact(out: &mut Vec<u8>, bytes: &[u8]) {
    assert_eq!(bytes.len(), 80);
    out.extend_from_slice(bytes);
}

fn library_record(version: &str, os: &str, created: &str) -> Vec<u8> {
    let mut record = Vec::new();
    record.extend(fixed("SAS", 8));
    record.extend(fixed("SAS", 8));
    record.extend(fixed("SASLIB", 8));
    record.extend(fixed(version, 8));
    record.extend(fixed(os, 8));
    record.extend(fixed("", 24));
    record.extend(fixed(created, 16));
    assert_eq!(record.len(), 80);
    record
}

fn member_data_records(name: &str, label: &str) -> [Vec<u8>; 2] {
    let mut first = Vec::new();
    first.extend(fixed("SAS", 8));
    first.extend(fixed(name, 8));
    first.extend(fixed("SASDATA", 8));
    first.extend(fixed("9.4", 8));
    first.extend(fixed("LINUX", 8));
    first.extend(fixed("", 24));
    first.extend(fixed("01JAN24:00:00:00", 16));
    assert_eq!(first.len(), 80);

    let mut second = Vec::new();
    second.extend(fixed("01JAN24:00:00:00", 16));
    second.extend(fixed("", 16));
    second.extend(fixed(label, 40));
    second.extend(fixed("    DATA", 8));
    assert_eq!(second.len(), 80);
    [first, second]
}

fn write_xpt_with_namestr_size(
    name: &str,
    label: &str,
    columns: &[Column],
    rows: &[Vec<Cell>],
    namestr_size: usize,
) -> Vec<u8> {
    assert!(columns.iter().all(|column| if column.numeric {
        (2..=8).contains(&column.length)
    } else {
        column.length >= 1
    }));
    let mut out = Vec::new();
    push_exact(
        &mut out,
        b"HEADER RECORD*******LIBRARY HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    );
    push_exact(
        &mut out,
        &library_record("9.4", "LINUX", "01JAN24:00:00:00"),
    );
    let mut library_second = fixed("01JAN24:00:00:00", 16);
    library_second.extend(fixed("", 64));
    push_exact(&mut out, &library_second);
    push_exact(
        &mut out,
        if namestr_size == 140 {
            b"HEADER RECORD*******MEMBER  HEADER RECORD!!!!!!!000000000000000001600000000140  "
        } else {
            b"HEADER RECORD*******MEMBER  HEADER RECORD!!!!!!!000000000000000001600000000136  "
        },
    );
    push_exact(
        &mut out,
        b"HEADER RECORD*******DSCRPTR HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    );
    for record in member_data_records(name, label) {
        push_exact(&mut out, &record);
    }
    let mut namestr_header = Vec::new();
    namestr_header.extend(b"HEADER RECORD*******NAMESTR HEADER RECORD!!!!!!!000000");
    namestr_header.extend(format!("{:04}", columns.len()).as_bytes());
    namestr_header.extend(b"00000000000000000000  ");
    push_exact(&mut out, &namestr_header);

    let mut position = 0usize;
    let mut namestrs = Vec::new();
    for (index, column) in columns.iter().enumerate() {
        let mut record = vec![0u8; namestr_size];
        record[0..2].copy_from_slice(&if column.numeric { 1i16 } else { 2i16 }.to_be_bytes());
        record[4..6].copy_from_slice(&(column.length as i16).to_be_bytes());
        record[6..8].copy_from_slice(&((index + 1) as i16).to_be_bytes());
        record[8..16].copy_from_slice(&fixed(&column.name, 8));
        record[16..56].copy_from_slice(&fixed(&column.label, 40));
        record[84..88].copy_from_slice(&(position as i32).to_be_bytes());
        position += column.length;
        namestrs.extend(record);
    }
    while namestrs.len() % 80 != 0 {
        namestrs.push(b' ');
    }
    out.extend(namestrs);
    push_exact(&mut out, OBS_HEADER);

    for row in rows {
        assert_eq!(row.len(), columns.len());
        for (column, cell) in columns.iter().zip(row) {
            match (column.numeric, cell) {
                (true, Cell::Ibm(value)) => {
                    out.extend(&value.to_be_bytes()[..column.length]);
                }
                (true, Cell::Missing(marker)) => {
                    let mut bytes = [0u8; 8];
                    bytes[0] = *marker;
                    out.extend(&bytes[..column.length]);
                }
                (false, Cell::Char(value)) => {
                    out.extend(fixed(value, column.length));
                }
                _ => panic!("cell type does not match column type"),
            }
        }
    }
    while out.len() % 80 != 0 {
        out.push(b' ');
    }
    out
}

fn write_xpt(name: &str, label: &str, columns: &[Column], rows: &[Vec<Cell>]) -> Vec<u8> {
    write_xpt_with_namestr_size(name, label, columns, rows, 140)
}

fn obs_offset(bytes: &[u8]) -> usize {
    bytes
        .windows(80)
        .position(|window| window == OBS_HEADER)
        .expect("test XPT has an OBS header")
        + 80
}

fn float_column(batch: &arrow_array::RecordBatch, index: usize) -> &Float64Array {
    batch
        .column(index)
        .as_any()
        .downcast_ref::<Float64Array>()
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
fn reads_metadata_schema_numeric_missing_and_character_rows() {
    let columns = [
        Column::numeric("NUM", "Numeric label", 8),
        Column::character("TEXT", "Text label", 10),
        Column::character("BLANK", "", 8),
    ];
    let bytes = write_xpt(
        "TEST",
        "Dataset label",
        &columns,
        &[
            vec![
                Cell::Ibm(0x4110_0000_0000_0000),
                Cell::Char("abc"),
                Cell::Char(""),
            ],
            vec![
                Cell::Ibm(0xC110_0000_0000_0000),
                Cell::Char("  a b"),
                Cell::Char("x"),
            ],
            vec![Cell::Missing(b'.'), Cell::Char("é"), Cell::Char("")],
        ],
    );
    let read = read_xpt_bytes(&bytes, None).unwrap();
    assert_eq!(read.metadata.format, DatasetFormat::XptV5);
    assert_eq!(read.metadata.dataset_name, "TEST");
    assert_eq!(
        read.metadata.dataset_label.as_deref(),
        Some("Dataset label")
    );
    assert_eq!(read.metadata.file_size as usize, bytes.len());
    assert_eq!(read.metadata.file_name, None);
    assert_eq!(read.metadata.records, Some(3));
    assert_eq!(read.row_count, 3);
    assert_eq!(read.batches.len(), 1);

    let schema = read.schema.as_ref();
    assert_eq!(schema.metadata().get("name").unwrap(), "TEST");
    assert_eq!(schema.metadata().get("label").unwrap(), "Dataset label");
    assert_eq!(
        schema.metadata().get("file_size").unwrap(),
        &bytes.len().to_string()
    );
    assert!(!schema.metadata().contains_key("file_name"));
    assert_eq!(schema.fields().len(), 3);
    assert!(schema.fields().iter().all(|field| field.is_nullable()));
    assert_eq!(schema.field(0).data_type(), &DataType::Float64);
    assert_eq!(schema.field(1).data_type(), &DataType::Utf8);
    assert_eq!(schema.field(0).metadata().get("length").unwrap(), "8");
    assert_eq!(
        schema.field(0).metadata().get("label").unwrap(),
        "Numeric label"
    );
    assert!(!schema.field(2).metadata().contains_key("label"));

    let batch = &read.batches[0];
    let numbers = float_column(batch, 0);
    assert_eq!(numbers.value(0), 1.0);
    assert_eq!(numbers.value(1), -1.0);
    assert!(numbers.is_null(2));
    let text = string_column(batch, 1);
    assert_eq!(text.value(0), "abc");
    assert_eq!(text.value(1), "  a b");
    assert_eq!(text.value(2), "é");
    let blank = string_column(batch, 2);
    assert!(!blank.is_null(0));
    assert_eq!(blank.value(0), "");
}

#[test]
fn reads_all_numeric_widths_and_zero_and_special_missing_values() {
    let columns = [
        Column::numeric("N2", "", 2),
        Column::numeric("N3", "", 3),
        Column::numeric("N4", "", 4),
        Column::numeric("N5", "", 5),
        Column::numeric("N6", "", 6),
        Column::numeric("N7", "", 7),
        Column::numeric("N8", "", 8),
    ];
    let one = 0x4110_0000_0000_0000;
    let bytes = write_xpt(
        "NUMS",
        "",
        &columns,
        &[
            vec![
                Cell::Ibm(one),
                Cell::Ibm(one),
                Cell::Ibm(one),
                Cell::Ibm(one),
                Cell::Ibm(one),
                Cell::Ibm(one),
                Cell::Ibm(one),
            ],
            vec![
                Cell::Ibm(0),
                Cell::Ibm(0),
                Cell::Ibm(0),
                Cell::Ibm(0),
                Cell::Ibm(0),
                Cell::Ibm(0),
                Cell::Ibm(0),
            ],
            vec![
                Cell::Missing(b'_'),
                Cell::Missing(b'A'),
                Cell::Missing(b'B'),
                Cell::Missing(b'M'),
                Cell::Missing(b'Z'),
                Cell::Missing(b'.'),
                Cell::Missing(b'A'),
            ],
        ],
    );
    let read = read_xpt_bytes(&bytes, None).unwrap();
    let batch = &read.batches[0];
    for index in 0..columns.len() {
        let values = float_column(batch, index);
        assert_eq!(values.value(0), 1.0, "column {index}");
        assert_eq!(values.value(1), 0.0, "column {index}");
        assert!(!values.is_null(1), "zero is not missing in column {index}");
        assert!(
            values.is_null(2),
            "missing marker is null in column {index}"
        );
    }
}

#[test]
fn reads_sas_specification_float_vectors_and_dates_as_numbers() {
    let columns = [Column::numeric("VALUE", "", 8)];
    let vectors = [
        (0x4110_0000_0000_0000, 1.0),
        (0xC110_0000_0000_0000, -1.0),
        (0x4264_0000_0000_0000, 100.0),
        (0x4118_0000_0000_0000, 1.5),
        (0x4080_0000_0000_0000, 0.5),
        (0x4128_0000_0000_0000, 2.5),
        // SAS dates are ordinary numeric day counts; 3653 is 1970-01-01.
        (0x43e4_5000_0000_0000, 3653.0),
    ];
    let rows = vectors
        .iter()
        .map(|(bits, _)| vec![Cell::Ibm(*bits)])
        .collect::<Vec<_>>();
    let read = read_xpt_bytes(&write_xpt("FLOATS", "", &columns, &rows), None).unwrap();
    let values = float_column(&read.batches[0], 0);
    for (row, (_, expected)) in vectors.iter().enumerate() {
        assert_eq!(values.value(row), *expected);
    }
}

#[test]
fn typed_zero_row_read_has_one_empty_batch_and_passes_core_rs_table_construction() {
    let columns = [
        Column::numeric("NUM", "", 8),
        Column::character("TEXT", "", 4),
    ];
    let read = read_xpt_bytes(&write_xpt("EMPTY", "", &columns, &[]), None).unwrap();
    assert_eq!(read.row_count, 0);
    assert_eq!(read.metadata.records, Some(0));
    assert_eq!(read.batches.len(), 1);
    assert_eq!(read.batches[0].num_rows(), 0);
    assert_eq!(read.batches[0].schema().as_ref(), read.schema.as_ref());

    let entry = DatasetEntry::new("empty")
        .with_schema(&read.schema)
        .with_domain("EM")
        .with_class("FINDINGS");
    let table = domain_table(
        &[(&entry, read.batches.as_slice())],
        Some("EM"),
        Some("FINDINGS"),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(table.batches().len(), 1);
    assert_eq!(table.batches()[0].num_rows(), 0);
}

#[test]
fn interior_all_space_rows_are_preserved_and_trailing_padding_is_stripped() {
    let columns = [Column::character("TEXT", "", 8)];
    let bytes = write_xpt(
        "PAD",
        "",
        &columns,
        &[
            vec![Cell::Char("A")],
            vec![Cell::Char("")],
            vec![Cell::Char("B")],
        ],
    );
    let read = read_xpt_bytes(&bytes, None).unwrap();
    assert_eq!(read.row_count, 3);
    let values = string_column(&read.batches[0], 0);
    assert_eq!(values.value(0), "A");
    assert_eq!(values.value(1), "");
    assert_eq!(values.value(2), "B");

    let trailing_ambiguous = write_xpt(
        "PAD",
        "",
        &columns,
        &[vec![Cell::Char("A")], vec![Cell::Char("")]],
    );
    let read = read_xpt_bytes(&trailing_ambiguous, None).unwrap();
    // SAS padding is itself spaces, so a final all-space row that starts in
    // the final sub-80-byte tail cannot be distinguished from that padding.
    assert_eq!(read.row_count, 1);
    assert_eq!(string_column(&read.batches[0], 0).value(0), "A");
}

#[test]
fn header_only_read_matches_full_read_schema_and_metadata_without_records() {
    let columns = [Column::numeric("NUM", "Numeric", 8)];
    let bytes = write_xpt(
        "TEST",
        "Label",
        &columns,
        &[vec![Cell::Ibm(0x4110_0000_0000_0000)]],
    );
    let full = read_xpt_bytes(&bytes, None).unwrap();
    let header = read_xpt_header_bytes(&bytes, None).unwrap();
    assert_eq!(header.schema, full.schema);
    assert_eq!(header.metadata.dataset_name, full.metadata.dataset_name);
    assert_eq!(header.metadata.dataset_label, full.metadata.dataset_label);
    assert_eq!(header.metadata.file_size, full.metadata.file_size);
    assert_eq!(header.metadata.records, None);
}

#[test]
fn reads_vax_136_byte_namestrs() {
    let columns = [Column::numeric("NUM", "", 8)];
    let bytes = write_xpt_with_namestr_size(
        "VAX",
        "",
        &columns,
        &[vec![Cell::Ibm(0x4110_0000_0000_0000)]],
        136,
    );
    let read = read_xpt_bytes(&bytes, None).unwrap();
    assert_eq!(read.row_count, 1);
    assert_eq!(float_column(&read.batches[0], 0).value(0), 1.0);
}

#[test]
fn file_and_dispatcher_reads_carry_path_and_file_name() {
    let columns = [Column::numeric("NUM", "", 8)];
    let bytes = write_xpt("FILE", "", &columns, &[]);
    let path = std::env::temp_dir().join(format!(
        "core-rs-io-test-{}-{}.xpt",
        std::process::id(),
        "file"
    ));
    std::fs::write(&path, &bytes).unwrap();
    let direct = read_xpt_file(&path).unwrap();
    let dispatched = read_dataset(&path).unwrap();
    let header = read_xpt_header_file(&path).unwrap();
    let dispatched_header = read_dataset_header(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    for read in [&direct, &dispatched] {
        assert_eq!(read.metadata.path.as_deref(), Some(path.as_path()));
        assert_eq!(
            read.metadata.file_name.as_deref(),
            path.file_name().and_then(|name| name.to_str())
        );
    }
    assert_eq!(header.schema, direct.schema);
    assert_eq!(dispatched_header.schema, direct.schema);
    assert_eq!(dispatched.row_count, 0);
}

#[test]
fn rejects_multi_dataset_xpt_with_second_member_byte_offset() {
    let columns = [Column::numeric("NUM", "", 8)];
    let first = write_xpt(
        "ONE",
        "",
        &columns,
        &[vec![Cell::Ibm(0x4110_0000_0000_0000)]],
    );
    let second = write_xpt(
        "TWO",
        "",
        &columns,
        &[vec![Cell::Ibm(0x4110_0000_0000_0000)]],
    );
    let mut combined = first.clone();
    combined.extend(&second);
    let error = read_xpt_bytes(&combined, None).unwrap_err();
    assert!(error.message.contains("multi-dataset"));
    assert_eq!(error.location.byte_offset, Some((first.len() + 240) as u64));
}

#[test]
fn rejects_invalid_lengths_headers_and_trailing_bytes_with_offsets() {
    let columns = [Column::numeric("NUM", "", 8)];
    let valid = write_xpt(
        "BAD",
        "",
        &columns,
        &[vec![Cell::Ibm(0x4110_0000_0000_0000)]],
    );

    let error = read_xpt_bytes(&valid[..valid.len() - 1], None).unwrap_err();
    assert!(error.message.contains("multiple of 80"));
    assert_eq!(error.location.byte_offset, Some((valid.len() - 1) as u64));

    let error = read_xpt_bytes(&valid[..160], None).unwrap_err();
    assert!(error.message.contains("truncated"));
    assert_eq!(error.location.byte_offset, Some(160));

    // Use a row wider than one 80-byte record so corrupt padding leaves a
    // tail too short to be mistaken for another complete row.
    let wide_columns = (0..13)
        .map(|index| Column::numeric(&format!("N{index:02}"), "", 8))
        .collect::<Vec<_>>();
    let wide = write_xpt("BAD", "", &wide_columns, &[vec![Cell::Ibm(0); 13]]);
    let mut corrupt_tail = wide.clone();
    let start = obs_offset(&corrupt_tail);
    corrupt_tail[start + 104] = b'X';
    let error = read_xpt_bytes(&corrupt_tail, None).unwrap_err();
    assert!(error.message.contains("truncated or corrupt"));
    assert_eq!(error.location.byte_offset, Some((start + 104) as u64));
}

#[test]
fn rejects_invalid_namestr_type_length_position_and_duplicate_names() {
    let columns = [
        Column::numeric("NUM", "", 8),
        Column::character("TEXT", "", 8),
    ];
    let valid = write_xpt("BAD", "", &columns, &[vec![Cell::Ibm(0), Cell::Char("x")]]);

    let mut invalid_type = valid.clone();
    invalid_type[640] = 0;
    invalid_type[641] = 9;
    let error = read_xpt_bytes(&invalid_type, None).unwrap_err();
    assert!(error.message.contains("variable type"));
    assert_eq!(error.location.column.as_deref(), Some("NUM"));

    let mut invalid_length = valid.clone();
    invalid_length[644..646].copy_from_slice(&1i16.to_be_bytes());
    let error = read_xpt_bytes(&invalid_length, None).unwrap_err();
    assert!(error.message.contains("length 1"));
    assert_eq!(error.location.column.as_deref(), Some("NUM"));

    let mut overlap = valid.clone();
    overlap[640 + 140 + 84..640 + 140 + 88].copy_from_slice(&0i32.to_be_bytes());
    let error = read_xpt_bytes(&overlap, None).unwrap_err();
    assert!(error.message.contains("overlapping"));

    let duplicate_columns = [columns[0].clone(), Column::numeric("NUM", "", 8)];
    let duplicate = write_xpt(
        "BAD",
        "",
        &duplicate_columns,
        &[vec![Cell::Ibm(0), Cell::Ibm(0)]],
    );
    let error = read_xpt_bytes(&duplicate, None).unwrap_err();
    assert!(error.message.contains("duplicate"));
    assert_eq!(error.location.column.as_deref(), Some("NUM"));
}

#[test]
fn diagnoses_invalid_utf8_in_label_and_character_cell() {
    let columns = [Column::character("TEXT", "Label", 8)];
    let valid = write_xpt("UTF8", "", &columns, &[vec![Cell::Char("abc")]]);

    let mut bad_label = valid.clone();
    bad_label[640 + 16] = 0xff;
    let error = read_xpt_bytes(&bad_label, None).unwrap_err();
    assert!(error.message.contains("invalid UTF-8"));
    assert_eq!(error.location.column.as_deref(), Some("TEXT"));
    assert_eq!(error.location.byte_offset, Some((640 + 16) as u64));

    let mut bad_cell = valid.clone();
    let start = obs_offset(&bad_cell);
    bad_cell[start] = 0xff;
    let error = read_xpt_bytes(&bad_cell, Some(Path::new("bad.xpt"))).unwrap_err();
    assert!(error.message.contains("invalid UTF-8"));
    assert_eq!(error.location.row, Some(1));
    assert_eq!(error.location.column.as_deref(), Some("TEXT"));
    assert_eq!(error.location.byte_offset, Some(start as u64));
    assert_eq!(error.path.as_deref(), Some(Path::new("bad.xpt")));
}

#[test]
fn unsupported_extension_is_a_clean_read_error() {
    let error = read_dataset("data.sas7bdat").unwrap_err();
    assert!(error.message.contains("unsupported dataset file extension"));
    assert_eq!(error.format, None);
}

#[test]
fn full_reads_populate_sha256_and_header_reads_leave_it_none() {
    let columns = [
        Column::numeric("NUM", "", 8),
        Column::character("TXT", "", 4),
    ];
    let rows = [vec![Cell::Ibm(1), Cell::Char("ab")]];
    let bytes = write_xpt("SHA", "", &columns, &rows);
    let expected = core_rs::digest::sha256_hex(&bytes);

    let from_bytes = read_xpt_bytes(&bytes, None).unwrap();
    assert_eq!(
        from_bytes.metadata.sha256.as_deref(),
        Some(expected.as_str())
    );
    assert_eq!(expected.len(), 64);

    let path =
        std::env::temp_dir().join(format!("core-rs-io-test-{}-sha256.xpt", std::process::id()));
    std::fs::write(&path, &bytes).unwrap();
    let from_file = read_xpt_file(&path).unwrap();
    let dispatched = read_dataset(&path).unwrap();
    let header_bytes = read_xpt_header_bytes(&bytes, None).unwrap();
    let header_file = read_xpt_header_file(&path).unwrap();
    let header_dispatch = read_dataset_header(&path).unwrap();

    // A one-byte difference in a character cell changes the digest.
    let changed_rows = [vec![Cell::Ibm(1), Cell::Char("ac")]];
    let mutated = write_xpt("SHA", "", &columns, &changed_rows);
    assert_eq!(mutated.len(), bytes.len());
    assert_eq!(
        mutated
            .iter()
            .zip(&bytes)
            .filter(|(left, right)| left != right)
            .count(),
        1
    );
    std::fs::write(&path, &mutated).unwrap();
    let changed = read_xpt_file(&path).unwrap();
    std::fs::remove_file(&path).unwrap();

    assert_eq!(
        from_file.metadata.sha256.as_deref(),
        Some(expected.as_str())
    );
    assert_eq!(
        dispatched.metadata.sha256.as_deref(),
        Some(expected.as_str())
    );
    assert!(changed.metadata.sha256.is_some());
    assert_ne!(changed.metadata.sha256, from_file.metadata.sha256);
    assert_eq!(header_bytes.metadata.sha256, None);
    assert_eq!(header_file.metadata.sha256, None);
    assert_eq!(header_dispatch.metadata.sha256, None);
}

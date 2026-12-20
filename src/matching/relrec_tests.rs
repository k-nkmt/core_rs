use super::*;
use crate::check::engine::validate_table;
use arrow_array::{ArrayRef, Decimal128Array, Float32Array, StringArray};
use arrow_schema::{Field, Schema};
use std::sync::Arc;

fn text_batch(names: &[&str], columns: Vec<Vec<Option<&str>>>) -> RecordBatch {
    let fields: Vec<Field> = names
        .iter()
        .map(|name| Field::new(*name, DataType::Utf8, true))
        .collect();
    let arrays: Vec<ArrayRef> = columns
        .into_iter()
        .map(|values| Arc::new(StringArray::from(values)) as ArrayRef)
        .collect();
    RecordBatch::try_new(Arc::new(Schema::new(fields)), arrays).unwrap()
}

fn relrec_batch(rows: &[(&str, &str, &str, &str, &str, &str)]) -> RecordBatch {
    let column = |index: usize| {
        rows.iter()
            .map(|row| {
                let cell = match index {
                    0 => row.0,
                    1 => row.1,
                    2 => row.2,
                    3 => row.3,
                    4 => row.4,
                    _ => row.5,
                };
                (!cell.is_empty()).then_some(cell)
            })
            .collect::<Vec<_>>()
    };
    text_batch(
        &[
            "STUDYID", "USUBJID", "RELID", "RDOMAIN", "IDVAR", "IDVARVAL",
        ],
        (0..6).map(column).collect(),
    )
}

/// A left-domain relation row after its counterparts still picks
/// them up; domains of unrelated keys never surface.
#[test]
fn counterpart_domains_follow_shared_relids() {
    let rel = vec![relrec_batch(&[
        ("S1", "U1", "R1", "AE", "", ""),
        ("S1", "U1", "R1", "EX", "", ""),
        ("S1", "U1", "R1", "FA", "", ""),
        ("S1", "U9", "R9", "DS", "", ""),
        ("S1", "U2", "R2", "DD", "", ""),
        ("S1", "U2", "R2", "FA", "", ""),
        ("S1", "U3", "", "AE", "", ""),
    ])];
    let meta = validate_table(&rel).unwrap();
    assert_eq!(
        relrec_counterpart_domains(&rel, &meta, "FA").unwrap(),
        ["AE", "EX", "DD"]
    );
}

/// Two sides pair through their own tables: each left row emits
/// once per side's linked origin in side declaration order.
#[test]
fn bind_many_pairs_each_side() {
    let rel = vec![relrec_batch(&[
        ("S1", "U1", "R1", "FA", "", ""),
        ("S1", "U1", "R1", "AE", "", ""),
        ("S1", "U1", "R1", "EX", "", ""),
    ])];
    let rel_meta = validate_table(&rel).unwrap();
    let left = vec![text_batch(
        &["STUDYID", "USUBJID", "FAOBJ"],
        vec![
            vec![Some("S1"), Some("S1")],
            vec![Some("U1"), Some("U1")],
            vec![Some("X"), Some("Y")],
        ],
    )];
    let left_meta = validate_table(&left).unwrap();
    let ae = vec![text_batch(
        &["STUDYID", "USUBJID", "AETERM"],
        vec![
            vec![Some("S1"), Some("S1")],
            vec![Some("U1"), Some("U9")],
            vec![Some("t"), Some("t")],
        ],
    )];
    let ae_meta = validate_table(&ae).unwrap();
    let ex = vec![text_batch(
        &["STUDYID", "USUBJID", "EXTRT"],
        vec![vec![Some("S1")], vec![Some("U1")], vec![Some("x")]],
    )];
    let ex_meta = validate_table(&ex).unwrap();

    let links = RelrecLinks::bind_many(
        &left_meta,
        &rel,
        &rel_meta,
        "FA",
        &[
            RelrecCounterpart {
                domain: "AE",
                meta: &ae_meta,
                batches: &ae,
            },
            RelrecCounterpart {
                domain: "EX",
                meta: &ex_meta,
                batches: &ex,
            },
        ],
        &Budget::default(),
    )
    .unwrap();
    let matched = links
        .match_batch_many(&left[0], 0, 0, &Budget::default())
        .unwrap();
    let pairs: Vec<(usize, usize, Option<(usize, usize)>)> = matched
        .pairs
        .iter()
        .map(|(side, row)| {
            (
                *side,
                row.left.row_in_batch,
                row.right
                    .map(|origin| (origin.batch_ordinal, origin.row_in_batch)),
            )
        })
        .collect();
    // Left row 0: AE row 0 and EX row 0 link on the shared
    // subject-level relation. Left row 1 shares the subject too,
    // so it pairs the same way. AE row 1 (U9) never links.
    assert_eq!(
        pairs,
        vec![
            (0, 0, Some((0, 0))),
            (1, 0, Some((0, 0))),
            (0, 1, Some((0, 0))),
            (1, 1, Some((0, 0))),
        ]
    );
}

/// Numeric dynamic cells render in canonical width-aware form before
/// the RELREC link's numeric-text normalization applies.
#[test]
fn record_level_numeric_links_normalize_decimal_spellings() {
    let float32: ArrayRef = Arc::new(Float32Array::from(vec![
        Some(1.0),
        Some(0.1),
        Some(f32::NAN),
    ]));
    assert!(populated_cell_equal(float32.as_ref(), 0, "01").unwrap());
    assert!(populated_cell_equal(float32.as_ref(), 1, "0.10").unwrap());
    assert!(!populated_cell_equal(float32.as_ref(), 2, "NaN").unwrap());

    let decimal: ArrayRef = Arc::new(
        Decimal128Array::from(vec![Some(120), Some(0)])
            .with_precision_and_scale(10, 2)
            .unwrap(),
    );
    assert!(populated_cell_equal(decimal.as_ref(), 0, "01.20").unwrap());
    assert!(populated_cell_equal(decimal.as_ref(), 1, "0").unwrap());
}

use super::*;
use arrow_array::{Decimal128Array, Float64Array, Int32Array, StringArray};
use arrow_schema::DataType;
use std::sync::Arc;

fn array_ref<A: arrow_array::Array + 'static>(array: A) -> arrow_array::ArrayRef {
    Arc::new(array) as arrow_array::ArrayRef
}

#[test]
fn seq_at_accepts_integral_float64_from_xpt() {
    let array = array_ref(Float64Array::from(vec![1.0, 2.0, 3.5, f64::NAN]));
    assert_eq!(seq_at(&array, 0), Some(1));
    assert_eq!(seq_at(&array, 1), Some(2));
    assert_eq!(seq_at(&array, 2), None, "fractional must reject");
    assert_eq!(seq_at(&array, 3), None, "NaN must reject");
}

#[test]
fn seq_at_accepts_decimal128_with_zero_fraction() {
    let array = array_ref(
        Decimal128Array::from(vec![12345i128, 12300, 1200])
            .with_precision_and_scale(38, 2)
            .unwrap(),
    );
    // 123.45 has a fractional part; 123.00 and 12.00 are integral.
    assert_eq!(seq_at(&array, 0), None);
    assert_eq!(seq_at(&array, 1), Some(123));
    assert_eq!(seq_at(&array, 2), Some(12));
}

#[test]
fn seq_at_reads_native_integers() {
    let array = array_ref(Int32Array::from(vec![7, -3]));
    assert_eq!(seq_at(&array, 0), Some(7));
    assert_eq!(seq_at(&array, 1), Some(-3));
}

#[test]
fn string_at_treats_empty_and_null_as_none() {
    let array = array_ref(StringArray::from(vec![Some("01-701"), Some(""), None]));
    assert_eq!(string_at(&array, 0).as_deref(), Some("01-701"));
    assert_eq!(string_at(&array, 1), None);
    assert_eq!(string_at(&array, 2), None);
}

#[test]
fn data_type_match_stability_for_dictionary_strings() {
    use arrow_array::{Int8Array, StringArray, builder::StringDictionaryBuilder};
    let mut builder = StringDictionaryBuilder::<arrow_array::types::Int32Type>::new();
    builder.append("alpha").unwrap();
    builder.append("beta").unwrap();
    builder.append("alpha").unwrap();
    let array = array_ref(builder.finish());
    assert_eq!(
        array.data_type(),
        &DataType::Dictionary(Box::new(DataType::Int32), Box::new(DataType::Utf8))
    );
    assert_eq!(string_at(&array, 0).as_deref(), Some("alpha"));
    assert_eq!(string_at(&array, 1).as_deref(), Some("beta"));
    assert_eq!(string_at(&array, 2).as_deref(), Some("alpha"));
    let _ = (Int8Array::from(vec![1i8]), StringArray::from(vec!["x"]));
}

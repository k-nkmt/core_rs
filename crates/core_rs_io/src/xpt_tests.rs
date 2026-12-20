use super::ibm_to_ieee;

fn value(bits: u64) -> f64 {
    ibm_to_ieee(&bits.to_be_bytes()).unwrap().unwrap()
}

#[test]
fn ibm_specification_vectors() {
    assert_eq!(value(0x4110_0000_0000_0000), 1.0);
    assert_eq!(value(0xC110_0000_0000_0000), -1.0);
    assert_eq!(value(0x4264_0000_0000_0000), 100.0);
    assert_eq!(value(0x4118_0000_0000_0000), 1.5);
    assert_eq!(value(0x4080_0000_0000_0000), 0.5);
    assert_eq!(value(0x4128_0000_0000_0000), 2.5);
    assert_eq!(value(0x0000_0000_0000_0000), 0.0);
    assert_eq!(value(0x8000_0000_0000_0000), 0.0);
}

#[test]
fn ibm_missing_values() {
    for first in [b'.', b'_'].into_iter().chain(b'A'..=b'Z') {
        let mut bytes = [0u8; 8];
        bytes[0] = first;
        assert_eq!(ibm_to_ieee(&bytes).unwrap(), None);
    }
}

#[test]
fn ibm_short_widths_are_right_padded() {
    assert_eq!(ibm_to_ieee(&[0x41, 0x10]).unwrap(), Some(1.0));
    assert_eq!(ibm_to_ieee(&[0xC1, 0x10, 0x00]).unwrap(), Some(-1.0));
}

#[test]
fn ibm_rejects_noncanonical_zero_fractions() {
    assert!(ibm_to_ieee(&[0x01, 0, 0, 0, 0, 0, 0, 0]).is_err());
}

#[test]
fn ibm_full_exponent_range_remains_finite() {
    assert_eq!(value(0x0000_0000_0000_0001), 2f64.powi(-312));
    assert_eq!(value(0x7fff_ffff_ffff_ffff), 2f64.powi(252));
    assert_eq!(value(0xffff_ffff_ffff_ffff), -2f64.powi(252));
}

#[test]
fn ibm_conversion_rounds_to_nearest_even() {
    // Around 8.0 the IEEE spacing is eight times the IBM fraction step at
    // this exponent. Four steps are exactly halfway; the even neighbor is
    // 8.0 itself. Twelve steps round to two IEEE steps above 8.0.
    assert_eq!(value(0x4180_0000_0000_0004), 8.0);
    assert_eq!(value(0x4180_0000_0000_000c), 8.0 + 2f64.powi(-48));
    // When the leading IBM hexadecimal digit is 1, all 53 significant
    // bits fit in IEEE f64 exactly.
    assert_eq!(value(0x4110_0000_0000_0001), 1.0 + f64::EPSILON);
}

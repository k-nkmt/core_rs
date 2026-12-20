//! Comparison semantics: missing values, case sensitivity, the string
//! family, and `Int64`.

use crate::common::*;
use arrow_array::ArrayRef;
use core_rs::{Budget, Column, Operand, Plan};

fn collect(plan: &Plan) -> Vec<String> {
    tags(&plan.collect(None, &Budget::default()).unwrap())
}

fn eq(left: ArrayRef, right: Operand) -> Plan {
    Plan::equal_to(Column::Chunks(vec![left]), right)
}

fn ne(left: ArrayRef, right: Operand) -> Plan {
    Plan::not_equal_to(Column::Chunks(vec![left]), right)
}

/// The full missing-value matrix over `""`, null, and a present value.
/// `""` and null are both absent but distinct inputs.
#[test]
fn missing_string_matrix() {
    let left = utf8(&[
        Some(""),
        Some(""),
        Some(""),
        None,
        None,
        None,
        Some("x"),
        Some("x"),
        Some("x"),
        Some("x"),
    ]);
    let right = utf8(&[
        Some(""),
        None,
        Some("x"),
        Some(""),
        None,
        Some("x"),
        Some(""),
        None,
        Some("x"),
        Some("y"),
    ]);
    let right = Operand::Column(Column::Chunks(vec![right]));

    assert_eq!(
        collect(&eq(left.clone(), right.clone())),
        [
            "pass", "pass", "pass", "pass", "pass", "pass", "pass", "pass", "fail", "pass"
        ]
    );
    assert_eq!(
        collect(&ne(left, right)),
        [
            "pass", "pass", "fail", "pass", "pass", "fail", "fail", "fail", "pass", "fail"
        ]
    );
}

/// `not_equal_to` and `not(equal_to)` differ only when both sides are
/// absent: `not_equal_to` passes (no value to violate), while `not`
/// inverts `equal_to`'s pass into a fail.
#[test]
fn not_equal_to_differs_from_negated_equal_to_when_both_absent() {
    let left = utf8(&[None, Some("a")]);
    let right = Operand::Column(Column::Chunks(vec![utf8(&[None, Some("a")])]));

    assert_eq!(collect(&ne(left.clone(), right.clone())), ["pass", "pass"]);
    assert_eq!(collect(&Plan::not(eq(left, right))), ["fail", "pass"]);
}

#[test]
fn absent_scalar_against_column() {
    let column = utf8(&[Some(""), None, Some("x")]);
    assert_eq!(
        collect(&eq(column.clone(), scalar_utf8(None))),
        ["pass", "pass", "pass"]
    );
    assert_eq!(
        collect(&ne(column, scalar_utf8(None))),
        ["pass", "pass", "fail"]
    );
}

#[test]
fn present_scalar_against_column() {
    let column = utf8(&[Some(""), None, Some("x"), Some("y")]);
    assert_eq!(
        collect(&eq(column.clone(), scalar_utf8(Some("x")))),
        ["pass", "pass", "fail", "pass"]
    );
    assert_eq!(
        collect(&ne(column, scalar_utf8(Some("x")))),
        ["fail", "fail", "pass", "fail"]
    );
}

#[test]
fn string_comparison_is_case_sensitive() {
    let column = utf8(&[Some("VISIT"), Some("visit"), Some("Visit")]);
    assert_eq!(
        collect(&eq(column.clone(), scalar_utf8(Some("VISIT")))),
        ["fail", "pass", "pass"]
    );
}

/// `Utf8` and `LargeUtf8` are one logical comparison type.
#[test]
fn mixed_utf8_and_large_utf8() {
    let left = utf8(&[Some("a"), Some("b"), None]);
    let right = Operand::Column(Column::Chunks(vec![large_utf8(&[
        Some("a"),
        Some("c"),
        None,
    ])]));
    assert_eq!(
        collect(&eq(left.clone(), right.clone())),
        ["fail", "pass", "pass"]
    );
    assert_eq!(collect(&ne(left, right)), ["pass", "fail", "pass"]);

    // A `LargeUtf8` scalar compares against a `Utf8` column.
    let column = utf8(&[Some("a"), Some("b")]);
    assert_eq!(
        collect(&eq(column, scalar_large_utf8(Some("a")))),
        ["fail", "pass"]
    );
}

#[test]
fn int64_zero_is_a_present_value() {
    let column = int64(&[Some(0), Some(1), None]);
    assert_eq!(
        collect(&eq(column.clone(), scalar_int64(Some(0)))),
        ["fail", "pass", "pass"]
    );
    assert_eq!(
        collect(&ne(column, scalar_int64(Some(0)))),
        ["pass", "fail", "fail"]
    );
}

#[test]
fn int64_typed_null_scalar() {
    let column = int64(&[Some(0), Some(1), None]);
    assert_eq!(
        collect(&eq(column.clone(), scalar_int64(None))),
        ["pass", "pass", "pass"]
    );
    assert_eq!(
        collect(&ne(column, scalar_int64(None))),
        ["fail", "fail", "pass"]
    );
}

#[test]
fn int64_column_against_column() {
    let left = int64(&[Some(0), Some(0), None]);
    let right = Operand::Column(Column::Chunks(vec![int64(&[Some(0), Some(1), None])]));
    assert_eq!(
        collect(&eq(left.clone(), right.clone())),
        ["fail", "pass", "pass"]
    );
    assert_eq!(collect(&ne(left, right)), ["pass", "fail", "pass"]);
}

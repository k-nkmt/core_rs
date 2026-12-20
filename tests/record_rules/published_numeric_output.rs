//! Published numeric shapes evaluated against the four Arrow numeric types.

use crate::common::*;
use arrow_array::ArrayRef;
use arrow_schema::DataType;
use core_rs::{Budget, CheckOutcome, ExecutionStatus, OutputValue};

#[derive(Clone, Copy)]
enum NumericKind {
    Int64,
    Float32,
    Float64,
    Decimal,
}

const KINDS: [NumericKind; 4] = [
    NumericKind::Int64,
    NumericKind::Float32,
    NumericKind::Float64,
    NumericKind::Decimal,
];

fn numeric_column(kind: NumericKind, values: &[Option<i128>], scale: i8) -> (DataType, ArrayRef) {
    match kind {
        NumericKind::Int64 => (
            DataType::Int64,
            int64(
                &values
                    .iter()
                    .map(|value| value.map(|v| v as i64))
                    .collect::<Vec<_>>(),
            ),
        ),
        NumericKind::Float32 => (
            DataType::Float32,
            float32(
                &values
                    .iter()
                    .map(|value| value.map(|v| v as f32))
                    .collect::<Vec<_>>(),
            ),
        ),
        NumericKind::Float64 => (
            DataType::Float64,
            float64(
                &values
                    .iter()
                    .map(|value| value.map(|v| v as f64))
                    .collect::<Vec<_>>(),
            ),
        ),
        NumericKind::Decimal => {
            let multiplier = 10i128.pow(scale as u32);
            let coefficients = values
                .iter()
                .map(|value| value.map(|units| units * multiplier))
                .collect::<Vec<_>>();
            (
                DataType::Decimal128(38, scale),
                decimal128(&coefficients, 38, scale),
            )
        }
    }
}

fn expected_numeric(kind: NumericKind, coefficient: i128, scale: i8) -> OutputValue {
    match kind {
        NumericKind::Int64 => OutputValue::Int64(coefficient as i64),
        NumericKind::Float32 | NumericKind::Float64 => OutputValue::Float64(coefficient as f64),
        NumericKind::Decimal => {
            OutputValue::Decimal128(coefficient * 10i128.pow(scale as u32), scale)
        }
    }
}

fn evaluate(
    yaml: &str,
    id: &str,
    batches: &[arrow_array::RecordBatch],
    domain: &str,
) -> TestReport {
    evaluate_yaml(
        yaml,
        id,
        batches,
        domain,
        "INTERVENTIONS",
        &Budget::default(),
    )
}

/// Synthetic zero-comparison shape: a zero dose must not carry a lot number.
const ZERO_COMPARISON_RULE: &str = r#"Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: EXDOSE
      operator: equal_to
      value: 0
    - name: EXLOT
      operator: non_empty
Core:
  Id: SYNTH-NUM-001
  Status: Draft
  Version: '1'
Description: "Synthetic fixture: flag records with a zero dose and a populated lot number."
Executability: Fully Executable
Outcome:
  Message: EXDOSE is zero but EXLOT is populated.
  Output Variables:
    - EXDOSE
    - EXLOT
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - INTERVENTIONS
  Domains:
    Include:
      - EX
Sensitivity: Record
"#;

/// Synthetic ordering-comparison shape with nested any/all emptiness groups.
const ORDERING_COMPARISON_RULE: &str = r#"Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: ECOCCUR
      operator: not_equal_to
      value: N
      value_is_literal: true
    - name: ECDOSE
      operator: less_than_or_equal_to
      value: 0
    - all:
        - any:
            - name: ECSTAT
              operator: empty
            - name: ECSTAT
              operator: not_exists
        - any:
            - name: ECDOSTXT
              operator: empty
            - name: ECDOSTXT
              operator: not_exists
Core:
  Id: SYNTH-NUM-002
  Status: Draft
  Version: '1'
Description: "Synthetic fixture: flag non-positive doses on occurred events without status or text."
Executability: Fully Executable
Outcome:
  Message: ECDOSE is not positive although the event occurred and neither ECSTAT nor ECDOSTXT is populated.
  Output Variables:
    - ECOCCUR
    - ECSTAT
    - ECDOSTXT
    - ECDOSE
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - INTERVENTIONS
  Domains:
    Include:
      - EC
  Use Case: INDH
Sensitivity: Record
"#;

/// Synthetic empty-check shape: a numeric character result requires the numeric result.
const EMPTY_CHECK_RULE: &str = r#"Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: --STRESC
      operator: non_empty
    - name: --STRESC
      operator: matches_regex
      value: ^-?(0|[1-9]\d*)(\.\d+)?$
    - name: --STRESN
      operator: empty
Core:
  Id: SYNTH-NUM-003
  Status: Draft
  Version: '1'
Description: "Synthetic fixture: flag records where the character result is numeric but the numeric result is empty."
Executability: Fully Executable
Outcome:
  Message: --STRESN is empty although --STRESC is numeric.
  Output Variables:
    - --STRESC
    - --STRESN
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - FINDINGS
  Domains:
    Include:
      - ALL
Sensitivity: Record
"#;

/// Synthetic numeric-conversion shape: the numeric result must equal the character result.
const NUMERIC_CONVERSION_RULE: &str = r#"Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: --STRESC
      operator: non_empty
    - name: --STRESN
      operator: exists
    - name: --STRESC
      operator: matches_regex
      value: ^-?(0|[1-9]\d*)(\.\d+)?$
    - any:
        - name: --STRESN
          operator: empty
        - name: --STRESC
          operator: not_equal_to
          type_insensitive: numeric
          value: --STRESN
Core:
  Id: SYNTH-NUM-004
  Status: Draft
  Version: '1'
Description: "Synthetic fixture: flag records where the numeric result does not match the numeric character result."
Executability: Fully Executable
Outcome:
  Message: --STRESC is numeric but --STRESN does not equal it.
  Output Variables:
    - --STRESC
    - --STRESN
    - --TESTCD
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - FINDINGS
  Domains:
    Include:
      - ALL
  Use Case: NONCLIN, INDH, PROD
Sensitivity: Record
"#;

#[test]
fn decimal_zero_and_output_across_numeric_types() {
    let yaml = ZERO_COMPARISON_RULE;
    for kind in KINDS {
        let (dose_type, dose) = numeric_column(kind, &[Some(0), Some(1)], 2);
        let (_, lot) = numeric_column(kind, &[Some(1), Some(1)], 2);
        let schema = schema(&[
            ("EXDOSE", dose_type.clone(), true),
            ("EXLOT", dose_type, true),
        ]);
        let batches = table(schema, vec![("EXDOSE", dose), ("EXLOT", lot)]);
        let report = evaluate(yaml, "ex.xpt", &batches, "EX");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        assert_eq!(report.record_findings().len(), 1);
        assert_eq!(report.record_findings()[0].origin().global_row, 0);
        assert_eq!(
            report.record_findings()[0].values()[0].value(),
            &expected_numeric(kind, 0, 2)
        );
    }
}

#[test]
fn decimal_ordering_and_output_across_numeric_types() {
    let yaml = ORDERING_COMPARISON_RULE;
    for kind in KINDS {
        let (dose_type, dose) = numeric_column(kind, &[Some(0), Some(1)], 2);
        let schema = schema(&[
            ("ECOCCUR", DataType::Utf8, true),
            ("ECSTAT", DataType::Utf8, true),
            ("ECDOSTXT", DataType::Utf8, true),
            ("ECDOSE", dose_type, true),
        ]);
        let batches = table(
            schema,
            vec![
                ("ECOCCUR", utf8(&[Some("Y"), Some("Y")])),
                ("ECSTAT", utf8(&[None, None])),
                ("ECDOSTXT", utf8(&[None, None])),
                ("ECDOSE", dose),
            ],
        );
        let report = evaluate(yaml, "ec.xpt", &batches, "EC");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{:?}",
            report.diagnostic()
        );
        assert_eq!(report.record_findings().len(), 1);
        assert_eq!(report.record_findings()[0].origin().global_row, 0);
        assert_eq!(
            report.record_findings()[0].values()[3].value(),
            &expected_numeric(kind, 0, 2)
        );
    }
}

#[test]
fn decimal_empty_and_output_across_numeric_types() {
    let yaml = EMPTY_CHECK_RULE;
    for kind in KINDS {
        let (stresn_type, stresn) = numeric_column(kind, &[Some(0), None], 2);
        let schema = schema(&[
            ("LBSTRESC", DataType::Utf8, true),
            ("LBSTRESN", stresn_type, true),
        ]);
        let batches = table(
            schema,
            vec![
                ("LBSTRESC", utf8(&[Some("0"), Some("0")])),
                ("LBSTRESN", stresn),
            ],
        );
        let report = evaluate_yaml(
            yaml,
            "lb.xpt",
            &batches,
            "LB",
            "FINDINGS",
            &Budget::default(),
        );
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{:?}",
            report.diagnostic()
        );
        assert_eq!(report.record_findings().len(), 1);
        assert_eq!(report.record_findings()[0].origin().global_row, 1);
        assert_eq!(
            report.record_findings()[0].values()[1].value(),
            &OutputValue::Null
        );
    }
}

#[test]
fn decimal_numeric_conversion_output_and_rows() {
    let yaml = NUMERIC_CONVERSION_RULE;
    for kind in KINDS {
        let (stresn_type, stresn) = numeric_column(kind, &[Some(1), Some(2)], 2);
        let schema = schema(&[
            ("LBSTRESC", DataType::Utf8, true),
            ("LBSTRESN", stresn_type, true),
            ("LBTESTCD", DataType::Utf8, true),
        ]);
        let batches = table(
            schema,
            vec![
                ("LBSTRESC", utf8(&[Some("1"), Some("1")])),
                ("LBSTRESN", stresn),
                ("LBTESTCD", utf8(&[Some("X"), Some("X")])),
            ],
        );
        let report = evaluate_yaml(
            yaml,
            "lb.xpt",
            &batches,
            "LB",
            "FINDINGS",
            &Budget::default(),
        );
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{:?}",
            report.diagnostic()
        );
        assert_eq!(report.record_findings().len(), 1);
        assert_eq!(report.record_findings()[0].origin().global_row, 1);
        assert_eq!(
            report.record_findings()[0].values()[1].value(),
            &expected_numeric(kind, 2, 2)
        );
    }
}

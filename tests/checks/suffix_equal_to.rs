use crate::common::*;
use arrow_schema::DataType;
use core_rs::{Budget, CheckOutcome, ExecutionStatus, Plan, StringOperand};

fn yaml(check: &str) -> String {
    format!(
        "Core:\n  Id: SUFFIX01\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: suffix matched\n\
         Check:\n{check}"
    )
}

fn rows(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect()
}

#[test]
fn literal_suffix_case_insensitive_unicode_width() {
    let batches = table(
        schema(&[("AEDUR", DataType::Utf8, true)]),
        vec![(
            "AEDUR",
            utf8(&[
                Some("AEDUR"),
                Some("aedur"),
                Some("DUR"),
                Some("UR"),
                Some(""),
                None,
                Some("åDUR"),
            ]),
        )],
    );
    let plan =
        Plan::suffix_equal_to("AEDUR", 3, StringOperand::Literal("dUr".to_string())).unwrap();
    assert_eq!(
        tags(&plan.collect(Some(&batches), &Budget::default()).unwrap()),
        ["fail", "fail", "fail", "pass", "pass", "pass", "fail"]
    );

    let report = evaluate_yaml(
        &yaml(
            "  all:\n    - name: AEDUR\n      operator: suffix_equal_to\n      suffix: 3\n      value: DUR\n      value_is_literal: true\n",
        ),
        "ds-test",
        &batches,
        None,
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(rows(&report), [0, 1, 2, 6]);
}

#[test]
fn column_operand_and_nulls() {
    let batches = table(
        schema(&[
            ("AEDUR", DataType::Utf8, true),
            ("SUFFIX", DataType::LargeUtf8, true),
        ]),
        vec![
            (
                "AEDUR",
                utf8(&[Some("AEDUR"), Some("AEEND"), Some("AEDUR"), None]),
            ),
            (
                "SUFFIX",
                large_utf8(&[Some("dur"), Some("END"), None, Some("DUR")]),
            ),
        ],
    );
    let plan =
        Plan::suffix_equal_to("AEDUR", 3, StringOperand::Column("SUFFIX".to_string())).unwrap();
    assert_eq!(
        tags(&plan.collect(Some(&batches), &Budget::default()).unwrap()),
        ["fail", "fail", "pass", "pass"]
    );

    let report = evaluate_yaml(
        &yaml(
            "  all:\n    - name: AEDUR\n      operator: suffix_equal_to\n      suffix: 3\n      value: SUFFIX\n",
        ),
        "ds-test",
        &batches,
        None,
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(rows(&report), [0, 1]);
}

#[test]
fn width_and_type_validation() {
    assert!(Plan::suffix_equal_to("AEDUR", 0, StringOperand::Literal("DUR".into())).is_err());
    for suffix in ["0", "true"] {
        let report = evaluate_yaml(
            &yaml(&format!(
                "  all:\n    - name: AEDUR\n      operator: suffix_equal_to\n      suffix: {suffix}\n      value: DUR\n      value_is_literal: true\n"
            )),
            "ds-test",
            &table(
                schema(&[("AEDUR", DataType::Utf8, true)]),
                vec![("AEDUR", utf8(&[Some("AEDUR")]))],
            ),
            None,
            None,
            &Budget::default(),
        );
        assert_eq!(report.status(), ExecutionStatus::Error);
        assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
    }

    let table = table(
        schema(&[("AEDUR", DataType::Int64, true)]),
        vec![("AEDUR", int64(&[Some(1)]))],
    );
    let plan = Plan::suffix_equal_to("AEDUR", 3, StringOperand::Literal("DUR".into())).unwrap();
    assert!(plan.collect(Some(&table), &Budget::default()).is_err());
}

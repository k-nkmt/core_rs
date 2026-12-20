//! `prefix_not_equal_to` and `does_not_equal_string_part`: the
//! adopted string-part operators — a character-width prefix
//! compared case-insensitively, and a first-capture extraction
//! compared verbatim — through the direct `Plan` API, minimal YAML
//! leaves, and a code-built rule.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, ExecutionStatus, Plan, Rule, Sensitivity, StringOperand,
};
use std::cell::Cell;

fn rule(check: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE20\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: value mismatch\n\
         Check:\n{check}"
    )
}

fn eval(yaml: &str, batches: &[RecordBatch]) -> TestReport {
    evaluate_yaml(yaml, "ds-test", batches, None, None, &Budget::default())
}

fn origins(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect()
}

fn collect(plan: &Plan, batches: &[RecordBatch]) -> Vec<String> {
    tags(&plan.collect(Some(batches), &Budget::default()).unwrap())
}

/// The CORE-900002 shape: `DOMAIN`'s first `prefix` characters must
/// not equal `AP`, compared case-insensitively. A cell shorter than
/// the width compares whole; null, empty, and a null operand fail.
#[test]
fn prefix_not_equal_to_literal() {
    let batches = table(
        schema(&[("DOMAIN", DataType::Utf8, true)]),
        vec![(
            "DOMAIN",
            utf8(&[
                Some("APDM"),
                Some("apdm"),
                Some("A"),
                Some("DM"),
                Some(""),
                None,
            ]),
        )],
    );
    let plan =
        Plan::prefix_not_equal_to("DOMAIN", 2, StringOperand::Literal("AP".to_string())).unwrap();
    assert_eq!(
        collect(&plan, &batches),
        ["pass", "pass", "fail", "fail", "fail", "fail"]
    );

    let yaml = rule(
        "  all:\n    - name: DOMAIN\n      operator: prefix_not_equal_to\n      prefix: 2\n      value: AP\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [2, 3, 4, 5]);
}

/// The same check against a per-row column operand — `A` vs `a`
/// folds equal and passes, a null comparator and a null cell fail.
#[test]
fn prefix_not_equal_to_column() {
    let batches = table(
        schema(&[
            ("DOMAIN", DataType::Utf8, true),
            ("DCOMP", DataType::LargeUtf8, true),
        ]),
        vec![
            ("DOMAIN", utf8(&[Some("A"), Some("BC"), None])),
            ("DCOMP", large_utf8(&[Some("a"), None, Some("x")])),
        ],
    );
    let plan =
        Plan::prefix_not_equal_to("DOMAIN", 2, StringOperand::Column("DCOMP".to_string())).unwrap();
    assert_eq!(collect(&plan, &batches), ["pass", "fail", "fail"]);

    let yaml = rule(
        "  all:\n    - name: DOMAIN\n      operator: prefix_not_equal_to\n      prefix: 2\n      value: DCOMP\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1, 2]);
}

/// The prefix is cut in Unicode scalar values before case folding:
/// `İ` (U+0130) lowercases to `i̇`, two scalars, so width 1 of
/// `İX` is `İ` — which does not fold to `i` and fails.
#[test]
fn prefix_cut_before_case_folding() {
    let batches = table(
        schema(&[("DOMAIN", DataType::Utf8, true)]),
        vec![("DOMAIN", utf8(&[Some("\u{0130}X"), Some("ix")]))],
    );
    let plan =
        Plan::prefix_not_equal_to("DOMAIN", 1, StringOperand::Literal("i".to_string())).unwrap();
    assert_eq!(collect(&plan, &batches), ["fail", "pass"]);
}

/// The CORE-900001 shape: `RDOMAIN` must equal the `SUPP(..)`
/// capture of the dataset name column — `dataset_name` in the
/// direct API, canonical `DSNAME` in a rule leaf. Extraction
/// searches unanchored, compares verbatim, and empty/null on either
/// side, no match, or a non-participating group pass.
fn supp_table(dataset_name: &str) -> Vec<RecordBatch> {
    table(
        schema(&[
            ("RDOMAIN", DataType::Utf8, true),
            (dataset_name, DataType::Utf8, true),
        ]),
        vec![
            (
                "RDOMAIN",
                utf8(&[
                    Some("AE"),
                    Some("DM"),
                    Some("AE"),
                    Some("AE"),
                    None,
                    Some(""),
                    Some("AE"),
                    Some("AE"),
                    Some("ae"),
                ]),
            ),
            (
                dataset_name,
                utf8(&[
                    Some("XXSUPPAE"),
                    Some("SUPPAE"),
                    Some("X"),
                    Some(""),
                    Some("SUPPAE"),
                    Some("SUPPAE"),
                    None,
                    Some("SUPPAESUPPDM"),
                    Some("SUPPAE"),
                ]),
            ),
        ],
    )
}

#[test]
fn string_part_column_direct() {
    let batches = supp_table("dataset_name");
    let plan = Plan::does_not_equal_string_part(
        "RDOMAIN",
        "SUPP(..)",
        StringOperand::Column("dataset_name".to_string()),
    )
    .unwrap();
    assert_eq!(
        collect(&plan, &batches),
        [
            "pass", "fail", "pass", "pass", "pass", "pass", "pass", "pass", "fail"
        ]
    );
}

/// The same leaf as a minimal Record Data rule. YAML operands use
/// canonical column names, so the dataset name column is `DSNAME`.
#[test]
fn string_part_yaml_leaf() {
    let batches = supp_table("DSNAME");
    let yaml = rule(
        "  all:\n    - name: RDOMAIN\n      operator: does_not_equal_string_part\n      regex: SUPP(..)\n      value: DSNAME\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1, 8]);

    // The same check over a literal operand: every row extracts
    // `ZZ` from `SUPPZZ`, so every non-empty `RDOMAIN` fails.
    let yaml = rule(
        "  all:\n    - name: RDOMAIN\n      operator: does_not_equal_string_part\n      regex: SUPP(..)\n      value: SUPPZZ\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1, 2, 3, 6, 7, 8]);
}

/// A code-built rule produces the same findings as the YAML leaf.
#[test]
fn string_part_code_built_rule() {
    let batches = table(
        schema(&[
            ("RDOMAIN", DataType::Utf8, true),
            ("DSNAME", DataType::Utf8, true),
        ]),
        vec![
            ("RDOMAIN", utf8(&[Some("AE"), Some("DM"), Some("ae")])),
            (
                "DSNAME",
                utf8(&[Some("SUPPAE"), Some("SUPPAE"), Some("SUPPAE")]),
            ),
        ],
    );
    let rule = Rule::record_data(
        Plan::all([Plan::does_not_equal_string_part(
            "RDOMAIN",
            "SUPP(..)",
            StringOperand::Column("DSNAME".to_string()),
        )
        .unwrap()]),
        "value mismatch",
        Sensitivity::Record,
    );
    let report = rule
        .evaluate_on_submission(&[DatasetEntry::new("suppae")], &Budget::default(), |_| {
            Ok::<_, String>(Some(batches.clone()))
        })
        .unwrap();
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(report), [1, 2]);
}

/// Extraction details: a group-less pattern takes the whole first
/// match; a first group absent from the first match extracts
/// nothing (no fallback to a later match or the full match); `^`
/// still anchors the search.
#[test]
fn string_part_capture_details() {
    let batches = table(
        schema(&[
            ("RDOMAIN", DataType::Utf8, true),
            ("DSNAME", DataType::Utf8, true),
        ]),
        vec![
            (
                "RDOMAIN",
                utf8(&[
                    Some("SUPPAE"),
                    Some("AE"),
                    Some("XX"),
                    Some("DM"),
                    Some("AE"),
                ]),
            ),
            (
                "DSNAME",
                utf8(&[
                    Some("SUPPAE"),     // no-group pattern matches whole "SUPPAE"
                    Some("SUPPAE"),     // same extraction, different name
                    Some("SUPPAESUPP"), // (AE)?SUPP: first match has no group
                    Some("XXSUPPAE"),   // ^SUPP(..): no match at start
                    Some("SUPPAE"),     // ^SUPP(..): captures AE
                ]),
            ),
        ],
    );

    let no_group = Plan::does_not_equal_string_part(
        "RDOMAIN",
        "SUPP..",
        StringOperand::Column("DSNAME".to_string()),
    )
    .unwrap();
    assert_eq!(
        collect(&no_group, &batches),
        ["pass", "fail", "fail", "fail", "fail"]
    );

    let optional_group = Plan::does_not_equal_string_part(
        "RDOMAIN",
        "(AE)?SUPP",
        StringOperand::Column("DSNAME".to_string()),
    )
    .unwrap();
    assert_eq!(
        collect(&optional_group, &batches),
        ["pass", "pass", "pass", "pass", "pass"]
    );

    let anchored = Plan::does_not_equal_string_part(
        "RDOMAIN",
        "^SUPP(..)",
        StringOperand::Column("DSNAME".to_string()),
    )
    .unwrap();
    assert_eq!(
        collect(&anchored, &batches),
        ["fail", "pass", "fail", "pass", "pass"]
    );
}

/// `regex` compiles with the shared syntax check: a malformed
/// pattern is a definition error and a backend-flagged one is
/// unsupported — both before the loader runs. A `prefix` width must
/// be a positive integer.
#[test]
fn definition_rejects_precede_the_loader() {
    let batches = table(
        schema(&[("RDOMAIN", DataType::Utf8, true)]),
        vec![("RDOMAIN", utf8(&[Some("AE")]))],
    );
    let cases: &[(&str, ExecutionStatus, &str)] = &[
        (
            "    - {name: RDOMAIN, operator: prefix_not_equal_to, value: AP, value_is_literal: true}",
            ExecutionStatus::Error,
            "Check.all[0].prefix",
        ),
        (
            "    - {name: RDOMAIN, operator: prefix_not_equal_to, prefix: 0, value: AP, value_is_literal: true}",
            ExecutionStatus::Error,
            "Check.all[0].prefix",
        ),
        (
            "    - {name: RDOMAIN, operator: prefix_not_equal_to, prefix: true, value: AP, value_is_literal: true}",
            ExecutionStatus::Error,
            "Check.all[0].prefix",
        ),
        (
            "    - {name: RDOMAIN, operator: prefix_not_equal_to, prefix: '2', value: AP, value_is_literal: true}",
            ExecutionStatus::Error,
            "Check.all[0].prefix",
        ),
        (
            "    - {name: RDOMAIN, operator: prefix_not_equal_to, prefix: -2, value: AP, value_is_literal: true}",
            ExecutionStatus::Error,
            "Check.all[0].prefix",
        ),
        (
            "    - {name: RDOMAIN, operator: does_not_equal_string_part, value: DSNAME}",
            ExecutionStatus::Error,
            "Check.all[0].regex",
        ),
        (
            "    - {name: RDOMAIN, operator: does_not_equal_string_part, regex: '[', value: DSNAME}",
            ExecutionStatus::Error,
            "Check.all[0].regex",
        ),
        (
            "    - {name: RDOMAIN, operator: does_not_equal_string_part, regex: '(?x)a', value: DSNAME}",
            ExecutionStatus::Unsupported,
            "Check.all[0].regex",
        ),
        // A malformed operand wins over the flagged pattern.
        (
            "    - {name: RDOMAIN, operator: does_not_equal_string_part, regex: '(?x)a', value: 1}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: RDOMAIN, operator: does_not_equal_string_part, regex: 4, value: DSNAME}",
            ExecutionStatus::Error,
            "Check.all[0].regex",
        ),
        (
            "    - {name: RDOMAIN, operator: does_not_equal_string_part, regex: 'SUPP(..)', value: $dataset_name}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: RDOMAIN, operator: does_not_equal_string_part, regex: 'SUPP(..)', value: [A]}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: RDOMAIN, operator: prefix_not_equal_to, prefix: 2, value: AP, type_insensitive: true}",
            ExecutionStatus::Unsupported,
            "Check.all[0].type_insensitive",
        ),
    ];
    for (leaf_yaml, status, path) in cases {
        let yaml = rule(&format!("  all:\n{leaf_yaml}\n"));
        let called = Cell::new(false);
        let report = evaluate_yaml_loader(&yaml, "ds-test", None, None, &Budget::default(), || {
            called.set(true);
            Ok::<_, std::convert::Infallible>(batches.as_slice())
        })
        .unwrap_or_else(|never| match never {});
        assert_eq!(report.status(), *status, "{leaf_yaml}");
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some(*path),
            "{leaf_yaml}"
        );
        assert!(!called.get(), "{leaf_yaml}");
    }
}

/// Schema checks precede evaluation: an absent operand column is not
/// an error — its rows `skip`; a mistyped operand column on a typed
/// zero-row table stays `incomplete`, a fully typed empty table
/// `skip`s.
#[test]
fn preflight_column_checks() {
    let yaml = rule(
        "  all:\n    - name: RDOMAIN\n      operator: does_not_equal_string_part\n      regex: SUPP(..)\n      value: DSNAME\n",
    );
    let complete = table(
        schema(&[
            ("RDOMAIN", DataType::Utf8, true),
            ("DSNAME", DataType::LargeUtf8, true),
        ]),
        vec![("RDOMAIN", utf8(&[])), ("DSNAME", large_utf8(&[]))],
    );
    let report = eval(&yaml, &complete);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    let missing_operand = table(
        schema(&[("RDOMAIN", DataType::Utf8, true)]),
        vec![("RDOMAIN", utf8(&[]))],
    );
    let report = eval(&yaml, &missing_operand);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());

    let yaml = rule(
        "  all:\n    - name: DOMAIN\n      operator: prefix_not_equal_to\n      prefix: 2\n      value: DCOMP\n",
    );
    let wrong_type = table(
        schema(&[
            ("DOMAIN", DataType::Utf8, true),
            ("DCOMP", DataType::Int64, true),
        ]),
        vec![("DOMAIN", utf8(&[])), ("DCOMP", int64(&[]))],
    );
    let report = eval(&yaml, &wrong_type);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

//! `prefix`/`suffix_is_*_contained_by` and their
//! `_case_insensitive` variants: the adopted affix-membership
//! operators — a character-width edge of each cell tested against a
//! literal list or a `distinct` `$id` set — through the direct `Plan`
//! API, minimal YAML leaves, and a code-built rule.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, EvaluationError, ExecutionStatus, Plan, Rule,
    RuleOperation, Sensitivity,
};
use std::cell::Cell;

fn rule(check: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE21\n  Version: \"1\"\n  Status: Draft\n\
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

fn domain_table(values: &[Option<&str>]) -> Vec<RecordBatch> {
    table(
        schema(&[("DOMAIN", DataType::Utf8, true)]),
        vec![("DOMAIN", utf8(values))],
    )
}

const CELLS: [Option<&str>; 7] = [
    Some("APDM"),
    Some("apdm"),
    Some("AP"),
    Some("DM"),
    Some("A"),
    Some(""),
    None,
];

/// CORE-900001's shape: `DOMAIN`'s first two characters must be on
/// the domain list. `AP`-prefixed cells pass — including `AP` itself,
/// a cell shorter than the width comparing whole — everything else,
/// null, and empty fail.
#[test]
fn prefix_membership_literal() {
    let batches = domain_table(&CELLS);
    let plan = Plan::prefix_is_not_contained_by("DOMAIN", 2, vec!["AP".to_string()]).unwrap();
    assert_eq!(
        collect(&plan, &batches),
        ["pass", "fail", "pass", "fail", "fail", "fail", "fail"]
    );

    let yaml = rule(
        "  all:\n    - name: DOMAIN\n      operator: prefix_is_not_contained_by\n      prefix: 2\n      value: [AP]\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1, 3, 4, 5, 6]);
}

/// The suffix counterpart: `DM`-suffixed cells pass, including the
/// width-exact `DM`.
#[test]
fn suffix_membership_literal() {
    let batches = domain_table(&CELLS);
    let plan = Plan::suffix_is_not_contained_by("DOMAIN", 2, vec!["DM".to_string()]).unwrap();
    assert_eq!(
        collect(&plan, &batches),
        ["pass", "fail", "fail", "pass", "fail", "fail", "fail"]
    );

    let yaml = rule(
        "  all:\n    - name: DOMAIN\n      operator: suffix_is_not_contained_by\n      suffix: 2\n      value: [DM]\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1, 2, 4, 5, 6]);
}

/// The case-insensitive variants lowercase the whole cell before
/// cutting the affix and match it against a folded copy of the list
/// — Unicode folding, so non-ASCII pairs fold too.
#[test]
fn case_insensitive_affix_membership() {
    let batches = domain_table(&CELLS);
    let prefix = Plan::prefix_is_not_contained_by_case_insensitive(
        "DOMAIN",
        2,
        vec!["A".to_string(), "AP".to_string()],
    )
    .unwrap();
    assert_eq!(
        collect(&prefix, &batches),
        ["pass", "pass", "pass", "fail", "pass", "fail", "fail"]
    );
    let suffix =
        Plan::suffix_is_not_contained_by_case_insensitive("DOMAIN", 2, vec!["DM".to_string()])
            .unwrap();
    assert_eq!(
        collect(&suffix, &batches),
        ["pass", "pass", "fail", "pass", "fail", "fail", "fail"]
    );

    let yaml = rule(
        "  all:\n    - name: DOMAIN\n      operator: prefix_is_not_contained_by_case_insensitive\n      prefix: 2\n      value: [A, AP]\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [3, 5, 6]);
}

/// An empty list fails every row — including null and empty cells,
/// which only whole-cell leaves pass.
#[test]
fn empty_list_fails_everything() {
    let batches = domain_table(&CELLS);
    for plan in [
        Plan::prefix_is_not_contained_by("DOMAIN", 2, vec![]).unwrap(),
        Plan::suffix_is_not_contained_by_case_insensitive("DOMAIN", 2, vec![]).unwrap(),
    ] {
        assert_eq!(collect(&plan, &batches), vec!["fail"; CELLS.len()]);
    }

    // A code-built rule rejects the empty fixed list before loading,
    // matching YAML.
    let rule = Rule::record_data(
        Plan::all([Plan::prefix_is_not_contained_by("DOMAIN", 2, vec![]).unwrap()]),
        "value mismatch",
        Sensitivity::Record,
    );
    let report = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ds-test")],
            &Budget::default(),
            |_| -> Result<Option<Vec<RecordBatch>>, String> {
                panic!("invalid fixed list must reject before loading")
            },
        )
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
}

/// The fold precedes the cut: U+0130 X lowercases to `i` +
/// combining dot + `x`, so width 1 sees `i` — and a U+00C4 list
/// element lowercases to U+00E4, so `AX` + U+00C4's suffix compares
/// as U+00E4. `LargeUtf8` scans the same, and empty batches are
/// skipped.
#[test]
fn unicode_fold_precedes_the_cut() {
    let batches = vec![
        RecordBatch::try_new(
            schema(&[("DOMAIN", DataType::LargeUtf8, true)]),
            vec![large_utf8(&[Some("\u{0130}X"), Some("AX\u{00c4}")])],
        )
        .unwrap(),
        RecordBatch::try_new(
            schema(&[("DOMAIN", DataType::LargeUtf8, true)]),
            vec![large_utf8(&[])],
        )
        .unwrap(),
        RecordBatch::try_new(
            schema(&[("DOMAIN", DataType::LargeUtf8, true)]),
            vec![large_utf8(&[Some("BZ"), None])],
        )
        .unwrap(),
    ];
    let plan =
        Plan::prefix_is_not_contained_by_case_insensitive("DOMAIN", 1, vec!["i".to_string()])
            .unwrap();
    assert_eq!(collect(&plan, &batches), ["pass", "fail", "fail", "fail"]);

    let plan = Plan::suffix_is_not_contained_by_case_insensitive(
        "DOMAIN",
        1,
        vec!["\u{00c4}".to_string()],
    )
    .unwrap();
    assert_eq!(collect(&plan, &batches), ["fail", "pass", "fail", "fail"]);
}

/// A same-table `distinct` set binds all three folds at once: the
/// byte-sorted set itself, the ASCII whole-cell copy, and the
/// Unicode affix copy. Each fold gets a leaf on its own column so
/// every leaf fails on at least one row the others pass: row 0 only
/// the sensitive leaf sees U+00C4 in the set, rows 2 and 4 fail only
/// the affix leaf, row 6 fails only the ASCII whole-cell leaf (`ap`
/// in the folded copy), and row 5 fails none.
fn fold_rule(check: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE22\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: value mismatch\n\
         Operations:\n  - id: $doms\n    operator: distinct\n    name: SRC\n\
         Check:\n{check}"
    )
}

fn fold_table() -> Vec<RecordBatch> {
    table(
        schema(&[
            ("VAL", DataType::Utf8, true),
            ("RAW", DataType::Utf8, true),
            ("ASC", DataType::Utf8, true),
            ("SRC", DataType::Utf8, true),
        ]),
        vec![
            (
                "VAL",
                utf8(&[
                    Some("ÄX"), // affix-CI: folds to U+00E4 X, prefix in set -> pass
                    Some("ÄX"), // same
                    Some("BX"), // affix-CI: `b` not in set -> fail (row 2)
                    Some("äx"), // affix-CI: U+00E4 in the folded copy -> pass
                    None,       // affix leaf fails null (row 4)
                    Some("äx"), // affix-CI passes; RAW and ASC below pass too
                    Some("äx"), // affix-CI passes
                ]),
            ),
            (
                "RAW",
                utf8(&[
                    Some("Ä"), // sensitive: contained -> fail (row 0)
                    Some("Z"),
                    Some("Z"),
                    Some("Z"),
                    None,      // whole-cell leaf passes null
                    Some("ä"), // sensitive: U+00E4 not spelled in set -> pass
                    Some("Z"),
                ]),
            ),
            (
                "ASC",
                utf8(&[
                    Some("Z"),
                    Some("Z"),
                    Some("Z"),
                    Some("Z"),
                    None,
                    Some("ä"),  // ASCII fold: U+00E4 still not in the folded set -> pass
                    Some("ap"), // ASCII fold: `ap` in the folded copy -> fail (row 6)
                ]),
            ),
            (
                "SRC",
                utf8(&[
                    Some("Ä"),
                    Some("AP"),
                    None,
                    Some("Ä"),
                    Some("Ä"),
                    None,
                    Some("AP"),
                ]),
            ),
        ],
    )
}

#[test]
fn distinct_set_binds_every_declared_fold() {
    let yaml = fold_rule(
        "  any:\n    - name: RAW\n      operator: is_contained_by\n      value: $doms\n    - name: ASC\n      operator: is_contained_by_case_insensitive\n      value: $doms\n    - name: VAL\n      operator: prefix_is_not_contained_by_case_insensitive\n      prefix: 1\n      value: $doms\n",
    );
    let report = eval(&yaml, &fold_table());
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(origins(&report), [0, 2, 4, 6]);

    // The code-built rule binds the same three lists for the same
    // findings.
    let rule = Rule::record_data(
        Plan::any([
            Plan::is_contained_by_operation("RAW", "$doms", false),
            Plan::is_contained_by_operation("ASC", "$doms", true),
            Plan::prefix_is_not_contained_by_operation("VAL", 1, "$doms", true).unwrap(),
        ]),
        "value mismatch",
        Sensitivity::Record,
    )
    .with_operations(vec![RuleOperation::distinct("$doms", "SRC", None)]);
    let report = rule
        .evaluate_on_submission(&[DatasetEntry::new("ds-test")], &Budget::default(), |_| {
            Ok::<_, String>(Some(fold_table()))
        })
        .unwrap();
    let report = &report.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(origins(report), [0, 2, 4, 6]);
}

/// A `distinct` set aggregated from an all-null source is empty: the
/// affix leaf fails every non-empty cell, and null cells too — no
/// folded copy is materialized for the unreferenced folds.
#[test]
fn empty_distinct_set_fails_every_cell() {
    let yaml = fold_rule(
        "  all:\n    - name: VAL\n      operator: suffix_is_not_contained_by_case_insensitive\n      suffix: 2\n      value: $doms\n",
    );
    let batches = table(
        schema(&[("VAL", DataType::Utf8, true), ("SRC", DataType::Utf8, true)]),
        vec![
            ("VAL", utf8(&[Some("Ä"), Some(""), None])),
            ("SRC", utf8(&[None, None, None])),
        ],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1, 2]);
}

/// The Unicode folded copy reserves `lowercase_bytes` per entry
/// against the working budget: the smallest limit that admits the
/// affix-CI rule strictly exceeds the one admitting the same rule
/// with a case-sensitive leaf — and everything is released when the
/// report drops.
#[test]
fn unicode_folded_copy_is_reserved_and_released() {
    let build = |ci: bool| {
        let leaf = if ci {
            "    - name: VAL\n      operator: prefix_is_not_contained_by_case_insensitive\n      prefix: 1\n      value: $doms\n"
        } else {
            "    - name: VAL\n      operator: prefix_is_not_contained_by\n      prefix: 1\n      value: $doms\n"
        };
        fold_rule(&format!("  all:\n{leaf}"))
    };
    let long = "Ä".repeat(32);
    let batches = table(
        schema(&[("VAL", DataType::Utf8, true), ("SRC", DataType::Utf8, true)]),
        vec![
            ("VAL", utf8(&[Some("ÄX")])),
            ("SRC", utf8(&[Some(long.as_str())])),
        ],
    );
    let admits = |yaml: &str, limit: usize| {
        let budget = Budget::new(Some(limit), None);
        let report = evaluate_yaml(yaml, "ds-test", &batches, None, None, &budget);
        let succeeded = report.status() == ExecutionStatus::Succeeded;
        if !succeeded {
            // A rejected rule produces no outcome or findings.
            assert!(report.outcome().is_none(), "{:?}", report.diagnostic());
            assert!(report.record_findings().is_empty());
        }
        drop(report);
        assert_eq!(
            budget.usage(),
            (0, 0),
            "working and result reservations release at limit {limit}"
        );
        succeeded
    };
    let minimum = |yaml: &str| {
        let mut low = 0usize;
        let mut high = 16 * 1024;
        assert!(
            admits(yaml, high),
            "tiny valid rule should fit at the search ceiling"
        );
        while high - low > 1 {
            let mid = low + (high - low) / 2;
            if admits(yaml, mid) {
                high = mid;
            } else {
                low = mid;
            }
        }
        high
    };
    let sensitive = minimum(&build(false));
    let unicode = minimum(&build(true));
    assert!(
        unicode > sensitive,
        "the Unicode folded copy adds a reservation: {unicode} vs {sensitive}"
    );
}

/// Definition errors fire before the loader: a missing or malformed
/// width, a wrong-kind or undefined `$id`, an empty fixed list, and
/// unsupported keys.
#[test]
fn definition_rejects_precede_the_loader() {
    let batches = domain_table(&[Some("AP")]);
    let cases: &[(&str, ExecutionStatus, &str)] = &[
        (
            "    - {name: DOMAIN, operator: prefix_is_not_contained_by, value: [AP], value_is_literal: true}",
            ExecutionStatus::Error,
            "Check.all[0].prefix",
        ),
        (
            "    - {name: DOMAIN, operator: prefix_is_not_contained_by, prefix: 0, value: [AP], value_is_literal: true}",
            ExecutionStatus::Error,
            "Check.all[0].prefix",
        ),
        (
            "    - {name: DOMAIN, operator: prefix_is_not_contained_by, prefix: true, value: [AP], value_is_literal: true}",
            ExecutionStatus::Error,
            "Check.all[0].prefix",
        ),
        (
            "    - {name: DOMAIN, operator: suffix_is_not_contained_by_case_insensitive, suffix: '2', value: [DM], value_is_literal: true}",
            ExecutionStatus::Error,
            "Check.all[0].suffix",
        ),
        (
            "    - {name: DOMAIN, operator: suffix_is_not_contained_by, prefix: 2, value: [DM], value_is_literal: true}",
            ExecutionStatus::Error,
            "Check.all[0].prefix",
        ),
        (
            "    - {name: DOMAIN, operator: prefix_is_not_contained_by, prefix: 2, value: []}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: DOMAIN, operator: prefix_is_not_contained_by, prefix: 2, value: $undefined}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: DOMAIN, operator: prefix_is_not_contained_by, prefix: 2, value: [A, 1]}",
            ExecutionStatus::Error,
            "Check.all[0].value[1]",
        ),
        // A malformed width wins over the flagged operand.
        (
            "    - {name: DOMAIN, operator: prefix_is_not_contained_by, prefix: 0, value: 1}",
            ExecutionStatus::Error,
            "Check.all[0].prefix",
        ),
        (
            // A scalar `record_count` is defined, but it cannot feed
            // the collection operand of a membership leaf. That
            // grain/type incompatibility is diagnosed at the leaf.
            "    - {name: DOMAIN, operator: prefix_is_not_contained_by, prefix: 2, value: $n}",
            ExecutionStatus::Error,
            "Check.all[0]",
        ),
        (
            // `type_insensitive` is not an operand of the affix
            // membership operators, so the key itself is invalid.
            "    - {name: DOMAIN, operator: prefix_is_not_contained_by_case_insensitive, prefix: 2, value: [AP], type_insensitive: true}",
            ExecutionStatus::Error,
            "Check.all[0].type_insensitive",
        ),
    ];
    let with_count = |leaf: &str| {
        format!(
            "Core:\n  Id: TESTRULE23\n  Version: \"1\"\n  Status: Draft\n\
             Description: a test rule\n\
             Executability: Fully Executable\n\
             Authorities:\n  - Organization: CDISC\n\
             Rule Type: Record Data\n\
             Sensitivity: Record\n\
             Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
             Outcome:\n  Message: value mismatch\n\
             Operations:\n  - id: $n\n    operator: record_count\n\
             Check:\n  all:\n{leaf}\n"
        )
    };
    for (leaf_yaml, status, path) in cases {
        // `$n` cases decode against a `record_count` operation.
        let yaml = if leaf_yaml.contains("$n") {
            with_count(leaf_yaml)
        } else {
            rule(&format!("  all:\n{leaf_yaml}\n"))
        };
        let called = Cell::new(false);
        let report = evaluate_yaml_loader(&yaml, "ds-test", None, None, &Budget::default(), || {
            called.set(true);
            Ok::<_, std::convert::Infallible>(batches.as_slice())
        })
        .unwrap_or_else(|never| match never {});
        assert_eq!(report.status(), *status, "{leaf_yaml}");
        let diagnostic = report.diagnostic().unwrap();
        assert_eq!(diagnostic.code, "invalid_definition", "{leaf_yaml}");
        assert_eq!(diagnostic.path.as_deref(), Some(*path), "{leaf_yaml}");
        assert!(!called.get(), "{leaf_yaml}");
    }
}

/// A code-built leaf validates the width up front: zero is
/// `InvalidDefinition`, no plan is built.
#[test]
fn code_built_width_must_be_positive() {
    for result in [
        Plan::prefix_is_not_contained_by("DOMAIN", 0, vec!["AP".to_string()]),
        Plan::suffix_is_not_contained_by_operation("DOMAIN", 0, "$doms", true),
    ] {
        match result {
            Err(EvaluationError::InvalidDefinition { reason }) => {
                assert!(reason.contains("positive"), "{reason}");
            }
            other => panic!("expected InvalidDefinition, got {other:?}"),
        }
    }
}

/// Schema checks precede evaluation: an absent column is not an
/// error — its rows `skip`; a mistyped column on a typed zero-row
/// table stays `incomplete`, a fully typed empty table `skip`s.
#[test]
fn preflight_column_checks() {
    let yaml = rule(
        "  all:\n    - name: DOMAIN\n      operator: prefix_is_not_contained_by\n      prefix: 2\n      value: [AP]\n      value_is_literal: true\n",
    );
    let complete = domain_table(&[]);
    let report = eval(&yaml, &complete);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    let missing = table(
        schema(&[("OTHER", DataType::Utf8, true)]),
        vec![("OTHER", utf8(&[]))],
    );
    let report = eval(&yaml, &missing);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());

    let wrong_type = table(
        schema(&[("DOMAIN", DataType::Int64, true)]),
        vec![("DOMAIN", int64(&[]))],
    );
    let report = eval(&yaml, &wrong_type);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

// ---------------------------------------------------------------------------
// Positive complements: `prefix`/`suffix_is_contained_by`
// ---------------------------------------------------------------------------

/// The positive prefix complement fails exactly the rows whose
/// width-character prefix is on the list — including `AP` itself, a
/// cell shorter than the width comparing whole — while null and empty
/// cells pass.
#[test]
fn positive_prefix_membership_literal() {
    let batches = domain_table(&CELLS);
    let plan = Plan::prefix_is_contained_by("DOMAIN", 2, vec!["AP".to_string()]).unwrap();
    assert_eq!(
        collect(&plan, &batches),
        ["fail", "pass", "fail", "pass", "pass", "pass", "pass"]
    );

    let yaml = rule(
        "  all:\n    - name: DOMAIN\n      operator: prefix_is_contained_by\n      prefix: 2\n      value: [AP]\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 2]);
}

/// The positive suffix complement: `DM`-suffixed cells fail,
/// including the width-exact `DM`.
#[test]
fn positive_suffix_membership_literal() {
    let batches = domain_table(&CELLS);
    let plan = Plan::suffix_is_contained_by("DOMAIN", 2, vec!["DM".to_string()]).unwrap();
    assert_eq!(
        collect(&plan, &batches),
        ["fail", "pass", "pass", "fail", "pass", "pass", "pass"]
    );

    let yaml = rule(
        "  all:\n    - name: DOMAIN\n      operator: suffix_is_contained_by\n      suffix: 2\n      value: [DM]\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 3]);
}

/// The positive case-insensitive variants lowercase the whole cell
/// before cutting the affix and match against a folded copy of the
/// list, so `apdm` fails a prefix leaf on `AP` and a width-exact `A`
/// folds into a one-character list.
#[test]
fn positive_case_insensitive_affix_membership() {
    let batches = domain_table(&CELLS);
    let prefix = Plan::prefix_is_contained_by_case_insensitive(
        "DOMAIN",
        2,
        vec!["A".to_string(), "AP".to_string()],
    )
    .unwrap();
    assert_eq!(
        collect(&prefix, &batches),
        ["fail", "fail", "fail", "pass", "fail", "pass", "pass"]
    );
    let suffix =
        Plan::suffix_is_contained_by_case_insensitive("DOMAIN", 2, vec!["DM".to_string()]).unwrap();
    assert_eq!(
        collect(&suffix, &batches),
        ["fail", "fail", "pass", "fail", "pass", "pass", "pass"]
    );

    let yaml = rule(
        "  all:\n    - name: DOMAIN\n      operator: prefix_is_contained_by_case_insensitive\n      prefix: 2\n      value: [A, AP]\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1, 2, 4]);
}

/// An empty list passes every row of a positive affix leaf — the
/// exact complement of the negative leaf — including null and empty
/// cells.
#[test]
fn positive_empty_list_passes_everything() {
    let batches = domain_table(&CELLS);
    for plan in [
        Plan::prefix_is_contained_by("DOMAIN", 2, vec![]).unwrap(),
        Plan::suffix_is_contained_by_case_insensitive("DOMAIN", 2, vec![]).unwrap(),
    ] {
        assert_eq!(collect(&plan, &batches), vec!["pass"; CELLS.len()]);
    }
}

/// The Unicode fold precedes the cut for the positive leaf exactly as
/// for the negative one: `"\u{0130}X"` lowercases to `i` + combining
/// dot + `x`, so width 1 sees `i` — failing the positive leaf on
/// `["i"]` and passing the negative complement. Multi-batch input
/// keeps row order and skips empty batches.
#[test]
fn positive_unicode_fold_precedes_the_cut() {
    let batches = vec![
        RecordBatch::try_new(
            schema(&[("DOMAIN", DataType::LargeUtf8, true)]),
            vec![large_utf8(&[Some("\u{0130}X"), Some("AX")])],
        )
        .unwrap(),
        RecordBatch::try_new(
            schema(&[("DOMAIN", DataType::LargeUtf8, true)]),
            vec![large_utf8(&[])],
        )
        .unwrap(),
        RecordBatch::try_new(
            schema(&[("DOMAIN", DataType::LargeUtf8, true)]),
            vec![large_utf8(&[Some("i"), None])],
        )
        .unwrap(),
    ];
    let positive =
        Plan::prefix_is_contained_by_case_insensitive("DOMAIN", 1, vec!["i".to_string()]).unwrap();
    assert_eq!(
        collect(&positive, &batches),
        ["fail", "pass", "fail", "pass"]
    );
    let negative =
        Plan::prefix_is_not_contained_by_case_insensitive("DOMAIN", 1, vec!["i".to_string()])
            .unwrap();
    assert_eq!(
        collect(&negative, &batches),
        ["pass", "fail", "pass", "fail"]
    );
}

/// A positive affix leaf composes Booleanly: `any` fails where either
/// edge is on its list, `all` fails only where both are, and `not`
/// inverts the positive leaf — including its null and empty `pass`es.
#[test]
fn positive_affix_membership_composes_booleanly() {
    let batches = domain_table(&CELLS);
    let prefix = || Plan::prefix_is_contained_by("DOMAIN", 2, vec!["AP".to_string()]).unwrap();
    let suffix = || Plan::suffix_is_contained_by("DOMAIN", 2, vec!["DM".to_string()]).unwrap();
    assert_eq!(
        collect(&Plan::any([prefix(), suffix()]), &batches),
        ["fail", "pass", "fail", "fail", "pass", "pass", "pass"]
    );
    assert_eq!(
        collect(&Plan::all([prefix(), suffix()]), &batches),
        ["fail", "pass", "pass", "pass", "pass", "pass", "pass"]
    );
    assert_eq!(
        collect(&Plan::not(prefix()), &batches),
        ["pass", "fail", "pass", "fail", "fail", "fail", "fail"]
    );
}

/// A same-table `distinct` set feeds the positive affix leaf through
/// both the YAML `value: $id` form and the code-built
/// `_operation` constructors — Unicode fold copy included.
#[test]
fn positive_distinct_set_binds() {
    let batches = table(
        schema(&[("VAL", DataType::Utf8, true), ("SRC", DataType::Utf8, true)]),
        vec![
            (
                "VAL",
                utf8(&[Some("APDM"), Some("apxx"), Some("XX"), Some(""), None]),
            ),
            ("SRC", utf8(&[Some("AP"), Some("AP"), None, None, None])),
        ],
    );
    let yaml = fold_rule(
        "  any:\n    - name: VAL\n      operator: prefix_is_contained_by_case_insensitive\n      prefix: 2\n      value: $doms\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(origins(&report), [0, 1]);

    let rule = Rule::record_data(
        Plan::any([
            Plan::prefix_is_contained_by_operation("VAL", 2, "$doms", true).unwrap(),
            Plan::suffix_is_contained_by_operation("VAL", 2, "$doms", true).unwrap(),
        ]),
        "value mismatch",
        Sensitivity::Record,
    )
    .with_operations(vec![RuleOperation::distinct("$doms", "SRC", None)]);
    let report = rule
        .evaluate_on_submission(&[DatasetEntry::new("ds-test")], &Budget::default(), |_| {
            Ok::<_, String>(Some(batches.clone()))
        })
        .unwrap();
    let report = &report.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    // `AP` is in the folded set: the prefix of rows 0/1 and the
    // width-exact whole-cell suffix of nothing here — `any` fails
    // rows 0 and 1 through the prefix leaf alone.
    assert_eq!(origins(report), [0, 1]);
}

/// An empty `distinct` set passes every row of a positive affix leaf
/// — null and empty cells included.
#[test]
fn positive_empty_distinct_set_passes_everything() {
    let yaml = fold_rule(
        "  all:\n    - name: VAL\n      operator: suffix_is_contained_by_case_insensitive\n      suffix: 2\n      value: $doms\n",
    );
    let batches = table(
        schema(&[("VAL", DataType::Utf8, true), ("SRC", DataType::Utf8, true)]),
        vec![
            ("VAL", utf8(&[Some("AP"), Some(""), None])),
            ("SRC", utf8(&[None, None, None])),
        ],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

/// The lowercase working reservation a case-insensitive scan takes is
/// bounded by the budget: an over-limit scan fails without leaking the
/// reservation, and the released budget admits the same scan again.
#[test]
fn positive_case_insensitive_scan_releases_working_on_failure() {
    let long = "A".repeat(4096);
    let batches = domain_table(&[Some(long.as_str())]);
    let plan =
        Plan::prefix_is_contained_by_case_insensitive("DOMAIN", 1, vec!["a".to_string()]).unwrap();
    let budget = Budget::new(Some(64), None);
    assert!(
        plan.collect(Some(&batches), &budget).is_err(),
        "the lowercase copy of a 4 KiB cell exceeds a 64-byte working limit"
    );
    assert_eq!(budget.usage(), (0, 0), "reservations release on failure");
}

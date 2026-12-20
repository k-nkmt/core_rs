//! `longer_than_or_equal_to`, `has_equal_length`, `prefix_equal_to`,
//! `suffix_not_equal_to`, `equals_string_part`, and the
//! case-insensitive `contains` pair: the complement string operators
//! through the direct `Plan` API, minimal YAML leaves, Boolean
//! composition, and operation-fed rules.

use crate::common::*;
use arrow_array::{ArrayRef, RecordBatch};
use arrow_schema::DataType;
use core_rs::operations::GroupedDistinctValues;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, ExecutionStatus, Plan, Rule, RuleOperation, Sensitivity,
    evaluate_rule_on_submission,
};
use std::collections::HashMap;
use std::sync::Arc;

fn rule(check: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE30\n  Version: \"1\"\n  Status: Draft\n\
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

fn one_column(name: &str, values: &[Option<&str>]) -> Vec<RecordBatch> {
    table(
        schema(&[(name, DataType::Utf8, true)]),
        vec![(name, utf8(values))],
    )
}

// ---------------------------------------------------------------------------
// longer_than_or_equal_to
// ---------------------------------------------------------------------------

/// Length 3 fails the threshold 3 (boundary included), length 2
/// passes; null passes, `""` passes for a positive threshold and
/// fails threshold 0.
#[test]
fn longer_than_or_equal_to_acceptance() {
    let cells: &[Option<&str>] = &[Some("abc"), Some("ab"), Some(""), None, Some("abcd")];
    let batches = one_column("NAME", cells);
    let plan = Plan::longer_than_or_equal_to("NAME", 3).unwrap();
    assert_eq!(
        collect(&plan, &batches),
        ["fail", "pass", "pass", "pass", "fail"]
    );

    let yaml =
        rule("  all:\n    - name: NAME\n      operator: longer_than_or_equal_to\n      value: 3\n");
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 4]);

    let plan = Plan::longer_than_or_equal_to("NAME", 0).unwrap();
    assert_eq!(
        collect(&plan, &batches),
        ["fail", "fail", "fail", "pass", "fail"]
    );

    assert!(Plan::longer_than_or_equal_to("NAME", -1).is_err());
}

// ---------------------------------------------------------------------------
// has_equal_length
// ---------------------------------------------------------------------------

/// `has_equal_length` fails exactly where `has_not_equal_length`
/// passes on comparable rows: equal lengths fail, differing lengths,
/// null/empty cells, and null operands pass.
#[test]
fn has_equal_length_threshold_and_column() {
    let cells: &[Option<&str>] = &[Some("DM"), Some("AE1"), Some(""), None, Some("APDM")];
    let batches = one_column("DOMAIN", cells);
    let plan = Plan::has_equal_length("DOMAIN", core_rs::LengthOperand::Threshold(2)).unwrap();
    assert_eq!(
        collect(&plan, &batches),
        ["fail", "pass", "pass", "pass", "pass"]
    );

    let yaml = rule(
        "  all:\n    - name: DOMAIN\n      operator: has_equal_length\n      value: 2\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);

    let table_schema = schema(&[
        ("LEFT", DataType::Utf8, true),
        ("RIGHT", DataType::Utf8, true),
    ]);
    let batches = table(
        table_schema,
        vec![
            ("LEFT", utf8(&[Some("ab"), Some("abc"), Some(""), None])),
            ("RIGHT", utf8(&[Some("xy"), Some("x"), None, Some("z")])),
        ],
    );
    let plan = Plan::has_equal_length("LEFT", core_rs::LengthOperand::Column("RIGHT".to_string()))
        .unwrap();
    assert_eq!(collect(&plan, &batches), ["fail", "pass", "pass", "pass"]);

    let yaml =
        rule("  all:\n    - name: LEFT\n      operator: has_equal_length\n      value: RIGHT\n");
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

// ---------------------------------------------------------------------------
// prefix_equal_to / suffix_not_equal_to
// ---------------------------------------------------------------------------

/// `prefix_equal_to` fails when the prefix case-folds to the operand;
/// a shorter cell compares whole; null/empty pass. `suffix_not_equal_to`
/// flips both the affix and the polarity: mismatched, null, and empty
/// fail.
#[test]
fn affix_equality_complements() {
    let cells: &[Option<&str>] = &[
        Some("HEXEN"),
        Some("hexen"),
        Some("HE"),
        Some("h"),
        Some(""),
        None,
    ];
    let batches = one_column("NAME", cells);

    let plan = Plan::prefix_equal_to("NAME", 2, core_rs::StringOperand::Literal("he".to_string()))
        .unwrap();
    assert_eq!(
        collect(&plan, &batches),
        ["fail", "fail", "fail", "pass", "pass", "pass"]
    );

    let yaml = rule(
        "  all:\n    - name: NAME\n      operator: prefix_equal_to\n      prefix: 2\n      value: he\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1, 2]);

    let plan =
        Plan::suffix_not_equal_to("NAME", 2, core_rs::StringOperand::Literal("EN".to_string()))
            .unwrap();
    assert_eq!(
        collect(&plan, &batches),
        ["pass", "pass", "fail", "fail", "fail", "fail"]
    );

    let yaml = rule(
        "  all:\n    - name: NAME\n      operator: suffix_not_equal_to\n      suffix: 2\n      value: EN\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [2, 3, 4, 5]);

    assert!(
        Plan::prefix_equal_to("NAME", 0, core_rs::StringOperand::Literal("x".to_string())).is_err()
    );
    assert!(
        Plan::suffix_not_equal_to("NAME", 0, core_rs::StringOperand::Literal("x".to_string()))
            .is_err()
    );
}

/// Column operands and Boolean composition: `any` of the affix pair
/// fails rows whose prefix matches or whose suffix mismatches.
#[test]
fn affix_complement_column_and_composition() {
    let table_schema = schema(&[
        ("LEFT", DataType::Utf8, true),
        ("RIGHT", DataType::Utf8, true),
    ]);
    let batches = table(
        table_schema,
        vec![
            ("LEFT", utf8(&[Some("abcd"), Some("xy"), Some("zzcd")])),
            ("RIGHT", utf8(&[Some("AB"), Some("yz"), Some("a")])),
        ],
    );
    let prefix = Plan::prefix_equal_to(
        "LEFT",
        2,
        core_rs::StringOperand::Column("RIGHT".to_string()),
    )
    .unwrap();
    assert_eq!(collect(&prefix, &batches), ["fail", "pass", "pass"]);

    let any = Plan::any([
        Plan::prefix_equal_to(
            "LEFT",
            2,
            core_rs::StringOperand::Column("RIGHT".to_string()),
        )
        .unwrap(),
        Plan::suffix_not_equal_to("LEFT", 2, core_rs::StringOperand::Literal("cd".to_string()))
            .unwrap(),
    ]);
    // row 0: prefix equal -> fail; row 1: suffix "xy" != "cd" -> fail;
    // row 2: prefix "zz" != "a" and suffix "cd" == "cd" -> pass.
    assert_eq!(collect(&any, &batches), ["fail", "fail", "pass"]);
}

// ---------------------------------------------------------------------------
// equals_string_part
// ---------------------------------------------------------------------------

/// The extracted part compared verbatim: row 0's operand `id=abc`
/// extracts `abc`, matching the cell — a fail; a non-participating
/// group extracts nothing and passes; null/empty pass.
#[test]
fn equals_string_part_acceptance() {
    let cells: &[Option<&str>] = &[Some("abc"), Some("abd"), Some(""), None];
    let batches = one_column("NAME", cells);
    let plan = Plan::equals_string_part(
        "NAME",
        r"id=(\w+)",
        core_rs::StringOperand::Literal("id=abc".to_string()),
    )
    .unwrap();
    assert_eq!(collect(&plan, &batches), ["fail", "pass", "pass", "pass"]);

    let yaml = rule(
        "  all:\n    - name: NAME\n      operator: equals_string_part\n      regex: 'id=(\\w+)'\n      value: id=abc\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);

    // No group participation: `(x)?` against `abc` matches empty at
    // position 0 with the group not participating — nothing extracted.
    let plan = Plan::equals_string_part(
        "NAME",
        r"(x)?",
        core_rs::StringOperand::Literal("abc".to_string()),
    )
    .unwrap();
    assert_eq!(collect(&plan, &batches), ["pass", "pass", "pass", "pass"]);

    assert!(
        Plan::equals_string_part(
            "NAME",
            "([",
            core_rs::StringOperand::Literal("x".to_string())
        )
        .is_err()
    );
}

// ---------------------------------------------------------------------------
// contains_case_insensitive / does_not_contain_case_insensitive — LIKE
// ---------------------------------------------------------------------------

/// Unicode folding on both sides: `INFORMED` matches `informed`,
/// `%`/`_` wildcards and `\` escapes keep their ASCII meaning under
/// folding, and the polarity of null/empty mirrors the case-sensitive
/// pair.
#[test]
fn contains_case_insensitive_like() {
    let cells: &[Option<&str>] = &[
        Some("SUBJECT WITHDREW INFORMED CONSENT"),
        Some("informed consent"),
        Some("ADVERSE EVENT"),
        Some(""),
        None,
    ];
    let batches = one_column("DSTERM", cells);

    let positive = Plan::contains_case_insensitive(
        "DSTERM",
        core_rs::StringOperand::Literal("informed".to_string()),
    );
    assert_eq!(
        collect(&positive, &batches),
        ["fail", "fail", "pass", "pass", "pass"]
    );

    let negative = Plan::does_not_contain_case_insensitive(
        "DSTERM",
        core_rs::StringOperand::Literal("informed".to_string()),
    );
    assert_eq!(
        collect(&negative, &batches),
        ["pass", "pass", "fail", "fail", "fail"]
    );

    let yaml = rule(
        "  all:\n    - name: DSTERM\n      operator: contains_case_insensitive\n      value: informed\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1]);

    let yaml = rule(
        "  all:\n    - name: DSTERM\n      operator: does_not_contain_case_insensitive\n      value: informed\n      value_is_literal: true\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [2, 3, 4]);
}

/// Wildcards and escapes under folding: `%` matches any run, `_` one
/// Unicode scalar, `\%` a literal percent — all case-folded.
#[test]
fn contains_case_insensitive_wildcards_and_escapes() {
    let batches = one_column(
        "V",
        &[
            Some("ABC"),
            Some("AXC"),
            Some("100%"),
            Some("aXc"),
            Some("ab"),
        ],
    );
    let contains = |needle: &str| {
        collect(
            &Plan::contains_case_insensitive(
                "V",
                core_rs::StringOperand::Literal(needle.to_string()),
            ),
            &batches,
        )
    };
    assert_eq!(contains("a_c"), ["fail", "fail", "pass", "fail", "pass"]);
    assert_eq!(contains("%"), ["fail", "fail", "fail", "fail", "fail"]);
    assert_eq!(contains("\\%"), ["pass", "pass", "fail", "pass", "pass"]);
    assert_eq!(contains("A%C"), ["fail", "fail", "pass", "fail", "pass"]);
    // `_` counts Unicode scalars, not bytes.
    let batches = one_column("V", &[Some("aéb"), Some("aééb")]);
    assert_eq!(
        collect(
            &Plan::contains_case_insensitive(
                "V",
                core_rs::StringOperand::Literal("A_B".to_string())
            ),
            &batches
        ),
        ["fail", "pass"]
    );
}

/// Unicode lowercase expansion folds the needle and haystack: `İ`
/// lowercases to `i` + combining dot, still matching the folded
/// haystack. A working budget too small for the folded text errors
/// and rolls back cleanly.
#[test]
fn contains_case_insensitive_unicode_and_budget() {
    let batches = one_column("V", &[Some("İX"), Some("ix"), Some("y")]);
    let plan = Plan::contains_case_insensitive(
        "V",
        core_rs::StringOperand::Literal("i\u{307}".to_string()),
    );
    assert_eq!(collect(&plan, &batches), ["fail", "pass", "pass"]);

    let text = "東京".repeat(300);
    let table_schema = schema(&[("V", DataType::Utf8, true)]);
    let batches = vec![
        batch(table_schema.clone(), vec![("V", utf8(&[Some("X")]))]),
        batch(table_schema, vec![("V", utf8(&[Some(text.as_str())]))]),
    ];
    let budget = Budget::new(Some(2048), None);
    let plan =
        Plan::contains_case_insensitive("V", core_rs::StringOperand::Literal("x".to_string()));
    let outcome = plan.collect(Some(&batches), &budget);
    assert!(outcome.is_err());
    assert_eq!(budget.usage(), (0, 0));
}

/// A column needle is folded too, and a `not` wrapper flips the leaf.
#[test]
fn contains_case_insensitive_column_and_not() {
    let table_schema = schema(&[
        ("HAY", DataType::Utf8, true),
        ("NEEDLE", DataType::Utf8, true),
    ]);
    let batches = table(
        table_schema,
        vec![
            ("HAY", utf8(&[Some("INFORMED CONSENT"), Some("AE"), None])),
            (
                "NEEDLE",
                utf8(&[Some("consent"), Some("consent"), Some("x")]),
            ),
        ],
    );
    let plan = Plan::contains_case_insensitive(
        "HAY",
        core_rs::StringOperand::Column("NEEDLE".to_string()),
    );
    assert_eq!(collect(&plan, &batches), ["fail", "pass", "pass"]);

    let yaml = rule(
        "  all:\n    - name: HAY\n      operator: contains_case_insensitive\n      value: NEEDLE\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);

    let not = Plan::not(Plan::contains_case_insensitive(
        "HAY",
        core_rs::StringOperand::Column("NEEDLE".to_string()),
    ));
    assert_eq!(collect(&not, &batches), ["pass", "fail", "fail"]);
}

// ---------------------------------------------------------------------------
// Case-insensitive grouped containment
// ---------------------------------------------------------------------------

/// Direct grouped leaves fold the lookup: member `death` in group A
/// matches the literal `DEATH` under `contains_case_insensitive` but
/// not byte-exact `contains`.
#[test]
fn direct_grouped_contains_case_insensitive() {
    let groups = Arc::new(GroupedDistinctValues::from_groups(HashMap::from([
        ("A".to_string(), vec!["death".to_string()]),
        ("B".to_string(), vec!["OTHER".to_string()]),
    ])));
    let batches = one_column("USUBJID", &[Some("A"), Some("B"), Some("C"), None]);
    let ci = Plan::contains_case_insensitive_grouped("USUBJID", "DEATH", groups.clone());
    assert_eq!(collect(&ci, &batches), ["fail", "pass", "pass", "pass"]);
    let exact = Plan::contains_grouped("USUBJID", "DEATH", groups.clone());
    assert_eq!(collect(&exact, &batches), ["pass", "pass", "pass", "pass"]);

    let negated = Plan::does_not_contain_case_insensitive_grouped("USUBJID", "DEATH", groups);
    assert_eq!(
        collect(&negated, &batches),
        ["pass", "fail", "fail", "fail"]
    );
}

/// The rule form: `name: $id` binds a grouped `distinct`; the folded
/// leaf fails subject A's row because `death` case-matches `DEATH`.
#[test]
fn rule_grouped_contains_case_insensitive() {
    let yaml = format!(
        "Core:\n  Id: TESTRULE31\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Operations:\n  - id: $ds\n    operator: distinct\n    name: DSDECOD\n    domain: DS\n    group: [USUBJID]\n\
         Outcome:\n  Message: mismatch\n\
         Check:\n  all:\n    - name: $ds\n      operator: contains_case_insensitive\n      value: DEATH\n      value_is_literal: true\n"
    );
    let inventory = [
        DatasetEntry::new("ss-id").with_domain("SS"),
        DatasetEntry::new("ds-id").with_domain("DS"),
    ];
    let ss_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("SSSTRESC", DataType::Utf8, true),
    ]);
    let ds_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DSDECOD", DataType::Utf8, true),
    ]);
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            table(
                ss_schema,
                vec![
                    ("USUBJID", utf8(&[Some("A"), Some("B"), Some("C")])),
                    ("SSSTRESC", utf8(&[Some("x"), Some("y"), Some("z")])),
                ],
            ),
        ),
        (
            "ds-id".to_string(),
            table(
                ds_schema,
                vec![
                    ("USUBJID", utf8(&[Some("A"), Some("B"), Some("C")])),
                    (
                        "DSDECOD",
                        utf8(&[Some("death"), Some("OTHER"), Some("OTHER")]),
                    ),
                ],
            ),
        ),
    ]);
    let report = select(
        evaluate_rule_on_submission(&yaml, &inventory, &Budget::default(), |id| {
            Ok::<_, String>(tables.get(id).cloned())
        })
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

/// A code-built composite-key grouped `distinct`: the tuple key
/// selects the set and the literal compares case-folded.
#[test]
fn code_built_composite_grouped_contains_case_insensitive() {
    let inventory = [
        DatasetEntry::new("ss-id").with_domain("SS"),
        DatasetEntry::new("ds-id").with_domain("DS"),
    ];
    let ss_schema = schema(&[
        ("K1", DataType::Utf8, true),
        ("K2", DataType::Utf8, true),
        ("SSSTRESC", DataType::Utf8, true),
    ]);
    let ds_schema = schema(&[
        ("K1", DataType::Utf8, true),
        ("K2", DataType::Utf8, true),
        ("DSDECOD", DataType::Utf8, true),
    ]);
    let tables = HashMap::from([
        (
            "ss-id".to_string(),
            table(
                ss_schema,
                vec![
                    ("K1", utf8(&[Some("A"), Some("A"), Some("B")])),
                    ("K2", utf8(&[Some("1"), Some("2"), Some("1")])),
                    ("SSSTRESC", utf8(&[Some("x"), Some("y"), Some("z")])),
                ],
            ),
        ),
        (
            "ds-id".to_string(),
            table(
                ds_schema,
                vec![
                    ("K1", utf8(&[Some("A"), Some("A"), Some("B")])),
                    ("K2", utf8(&[Some("1"), Some("2"), Some("1")])),
                    (
                        "DSDECOD",
                        utf8(&[Some("death"), Some("OTHER"), Some("death")]),
                    ),
                ],
            ),
        ),
    ]);
    let rule = Rule::record_data(
        Plan::all([Plan::does_not_contain_case_insensitive_grouped_operation(
            "$ds", "DEATH",
        )]),
        "mismatch",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::distinct(
            "$ds",
            "DSDECOD",
            Some(vec!["K1".to_string(), "K2".to_string()]),
        )
        .with_domain("DS"),
    ]);
    let report = select(
        rule.evaluate_on_submission(&inventory, &Budget::default(), |id| {
            Ok::<_, String>(tables.get(id).cloned())
        })
        .unwrap(),
        "ss-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // (A,2) lacks a case-folded DEATH; (A,1) and (B,1) have one.
    assert_eq!(origins(&report), [1]);
}

// ---------------------------------------------------------------------------
// Case-insensitive operation lists (distinct sets)
// ---------------------------------------------------------------------------

/// A `distinct` `$id` set feeds the set-left CI leaf: `SYS` and `sys`
/// both case-fold onto the set member; null fails the negated leaf.
#[test]
fn code_built_operation_list_contains_case_insensitive() {
    let batches = table(
        schema(&[("VAL", DataType::Utf8, true), ("SRC", DataType::Utf8, true)]),
        vec![
            ("VAL", utf8(&[Some("sys"), Some("ZZ"), None])),
            ("SRC", utf8(&[Some("SYS"), Some("SYS"), Some("SYS")])),
        ],
    );
    let inventory = [DatasetEntry::new("ds-id").with_domain("DS")];
    let tables = HashMap::from([("ds-id".to_string(), batches)]);
    let build = |check: Plan| {
        Rule::record_data(Plan::all([check]), "mismatch", Sensitivity::Record)
            .with_operations(vec![RuleOperation::distinct("$codes", "SRC", None)])
    };
    let evaluate = |check: Plan| {
        let rule = build(check);
        let submission = rule
            .evaluate_on_submission(&inventory, &Budget::default(), |id| {
                Ok::<_, String>(tables.get(id).cloned())
            })
            .unwrap();
        let report = select(submission, "ds-id");
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        origins(&report)
    };
    assert_eq!(
        evaluate(
            Plan::contains_case_insensitive_operation_list(
                "$codes",
                core_rs::StringOperand::Column("VAL".to_string()),
            )
            .unwrap(),
        ),
        [0]
    );
    assert_eq!(
        evaluate(
            Plan::does_not_contain_case_insensitive_operation_list(
                "$codes",
                core_rs::StringOperand::Column("VAL".to_string()),
            )
            .unwrap(),
        ),
        [1, 2]
    );
}

// ---------------------------------------------------------------------------
// split_parts_have_equal_length / split_parts_have_unequal_length
// ---------------------------------------------------------------------------

fn split_cells() -> Vec<Option<&'static str>> {
    vec![
        Some("ab/cd"),     // 0: 2 parts equal -> equal fails, unequal passes
        Some("ab/c"),      // 1: 2 parts unequal -> unequal fails, equal passes
        Some("ab/cd/ef"),  // 2: 3 parts equal
        Some("ab/cd/e"),   // 3: 3 parts unequal
        Some("abc"),       // 4: no separator -> both pass
        Some("/abc"),      // 5: parts 0 vs 3 -> unequal
        Some("/"),         // 6: parts 0 vs 0 -> equal
        Some(""),          // 7: empty -> both pass
        None,              // 8: null -> both pass
        Some("あい/うえ"), // 9: 2 == 2 multibyte -> equal
        Some("あい/a"),    // 10: 2 != 1 multibyte -> unequal
    ]
}

fn split_batches() -> Vec<RecordBatch> {
    table(
        schema(&[("CODE", DataType::Utf8, true)]),
        vec![("CODE", utf8(&split_cells()))],
    )
}

fn split_yaml(operator: &str, extra: &str) -> String {
    rule(&format!(
        "  all:\n    - name: CODE\n      operator: {operator}\n{extra}"
    ))
}

#[test]
fn split_parts_have_equal_length_acceptance() {
    let batches = split_batches();
    let plan = Plan::split_parts_have_equal_length("CODE", "/").unwrap();
    assert_eq!(
        collect(&plan, &batches),
        [
            "fail", "pass", "fail", "pass", "pass", "pass", "fail", "pass", "pass", "fail", "pass"
        ]
    );

    let yaml = split_yaml("split_parts_have_equal_length", "");
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(origins(&report), [0, 2, 6, 9]);
}

#[test]
fn split_parts_have_unequal_length_acceptance() {
    let batches = split_batches();
    let plan = Plan::split_parts_have_unequal_length("CODE", "/").unwrap();
    assert_eq!(
        collect(&plan, &batches),
        [
            "pass", "fail", "pass", "fail", "pass", "fail", "pass", "pass", "pass", "pass", "fail"
        ]
    );

    let yaml = split_yaml("split_parts_have_unequal_length", "");
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1, 3, 5, 10]);
}

#[test]
fn split_parts_custom_multi_char_separator() {
    let batches = table(
        schema(&[("CODE", DataType::Utf8, true)]),
        vec![(
            "CODE",
            utf8(&[Some("aa--bb"), Some("aa--b"), Some("aa/bb"), Some("--")]),
        )],
    );
    let plan = Plan::split_parts_have_equal_length("CODE", "--").unwrap();
    assert_eq!(collect(&plan, &batches), ["fail", "pass", "pass", "fail"]);

    let yaml = split_yaml("split_parts_have_equal_length", "      separator: \"--\"\n");
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 3]);

    let yaml = split_yaml("split_parts_have_equal_length", "      separator: \"-\"\n");
    let report = eval(&yaml, &batches);
    // Single-dash splits "--" into three empty parts of equal length
    // while "aa--bb" gains a zero-length middle part (unequal).
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [3]);
}

#[test]
fn split_parts_rejects_empty_separator_and_bad_yaml_shapes() {
    assert!(Plan::split_parts_have_equal_length("CODE", "").is_err());
    assert!(Plan::split_parts_have_unequal_length("CODE", "").is_err());

    let batches = split_batches();
    for (extra, needle) in [
        ("      separator: \"\"\n", "separator"),
        ("      separator: [\"/\"]\n", "separator"),
        ("      value: x\n", "value"),
    ] {
        let yaml = split_yaml("split_parts_have_equal_length", extra);
        let report = eval(&yaml, &batches);
        assert_eq!(
            report.status(),
            ExecutionStatus::Error,
            "{extra}: {:?}",
            report.diagnostic()
        );
        let diagnostic = report.diagnostic().expect("error diagnostic");
        assert!(
            diagnostic
                .path
                .as_deref()
                .is_some_and(|path| path.contains(needle)),
            "{extra}: {:?}",
            diagnostic.path
        );
    }
}

#[test]
fn split_parts_boolean_composition() {
    let batches = split_batches();
    let yaml = rule(
        "  all:\n    - not:\n        name: CODE\n        operator: split_parts_have_equal_length\n    - any:\n        - name: CODE\n          operator: split_parts_have_unequal_length\n        - name: CODE\n          operator: split_parts_have_equal_length\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // `not equal` fails exactly where unequal fails; the `any` of both
    // polarities fires wherever a split comparison exists, so the
    // intersection is the unequal rows.
    assert_eq!(origins(&report), [1, 3, 5, 10]);
}

#[test]
fn split_parts_non_text_column_incomplete_missing_column_skip() {
    let numeric = table(
        schema(&[("CODE", DataType::Int64, true)]),
        vec![("CODE", int64(&[Some(1), Some(2)]))],
    );
    let yaml = split_yaml("split_parts_have_equal_length", "");
    let report = eval(&yaml, &numeric);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);

    let batches = split_batches();
    let yaml = rule("  all:\n    - name: MISSING\n      operator: split_parts_have_equal_length\n");
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
}

#[test]
fn split_parts_mapped_id_text_target() {
    let yaml = format!(
        "Core:\n  Id: TESTRULE30\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Operations:\n  - id: $mapped\n    operator: map\n    map:\n      - USUBJID: A\n        output: ab/cd\n      - USUBJID: B\n        output: ab/c\n\
         Outcome:\n  Message: value mismatch\n\
         Check:\n  all:\n    - name: $mapped\n      operator: split_parts_have_equal_length\n"
    );
    let batches = table(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("CODE", DataType::Utf8, true),
        ]),
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("B"), Some("A"), None])),
            ("CODE", utf8(&[Some("x"), Some("x"), Some("x"), Some("x")])),
        ],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    // Rows 0 and 2 map to `ab/cd` (equal parts, fail); row 1 maps to
    // the unequal `ab/c` and the unmapped null-key row passes.
    assert_eq!(origins(&report), [0, 2]);
}

// ---------------------------------------------------------------------------
// is_title_case / is_not_title_case
// ---------------------------------------------------------------------------

fn title_batches(cells: &[Option<&str>]) -> Vec<RecordBatch> {
    table(
        schema(&[("TERM", DataType::Utf8, true)]),
        vec![("TERM", utf8(cells))],
    )
}

fn title_yaml(operator: &str, extra: &str) -> String {
    rule(&format!(
        "  all:\n    - name: TERM\n      operator: {operator}\n{extra}"
    ))
}

fn title_case_cells() -> Vec<Option<&'static str>> {
    vec![
        Some("Adverse Event"),       // 0: title case
        Some("Adverse event"),       // 1: last word strong, lowercase -> not title
        Some("Date of Birth"),       // 2: title case
        Some("Date Of Birth"),       // 3: uppercase minor -> not title
        Some("A Study of the Art"),  // 4: title case
        Some("Study: The Overview"), // 5: post-colon strong -> title case
        Some("Study: the Overview"), // 6: post-colon lowercase major -> not title
        Some("Look In"),             // 7: last-word minor capitalized -> title case
        Some("Look in"),             // 8: last-word minor lowercase -> not title
        Some("ECG Result"),          // 9: acronym -> title case
        Some("USUBJID and AE"),      // 10: acronyms + minor -> title case
        Some("Q1 Summary"),          // 11: title case
        Some("Visit A Day"),         // 12: non-strong uppercase minor "A" -> not title
        Some("A Day"),               // 13: strong single letter -> title case
        Some("Up-to-Date"),          // 14: hyphen compound -> title case
        Some("State-of-the-Art"),    // 15: title case
        Some("In-Depth Analysis"),   // 16: title case
        Some("Check-In"),            // 17: trailing strong subword -> title case
        Some("Day/Month"),           // 18: slash compound -> title case
        Some("(Adverse Event)"),     // 19: bracket trimming -> title case
        Some("Patient's Visit"),     // 20: possessive -> title case
        Some("adverse Event"),       // 21: lowercase first -> not title
        Some("ADVERSE EVENT"),       // 22: all-caps acronyms everywhere -> title case
    ]
}

#[test]
fn is_title_case_acceptance() {
    let batches = title_batches(&title_case_cells());
    let plan = Plan::is_title_case("TERM");
    let outcomes = collect(&plan, &batches);
    let expected_fail = [0, 2, 4, 5, 7, 9, 10, 11, 13, 14, 15, 16, 17, 18, 19, 20, 22];
    for (index, outcome) in outcomes.iter().enumerate() {
        assert_eq!(
            outcome == "fail",
            expected_fail.contains(&index),
            "row {index}: {outcome} ({:?})",
            title_case_cells()[index]
        );
    }

    let yaml = title_yaml("is_title_case", "");
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(origins(&report), expected_fail);
}

#[test]
fn is_not_title_case_acceptance() {
    let batches = title_batches(&title_case_cells());
    let plan = Plan::is_not_title_case("TERM");
    let outcomes = collect(&plan, &batches);
    let expected_fail = [1, 3, 6, 8, 12, 21];
    for (index, outcome) in outcomes.iter().enumerate() {
        assert_eq!(
            outcome == "fail",
            expected_fail.contains(&index),
            "row {index}: {outcome} ({:?})",
            title_case_cells()[index]
        );
    }

    let yaml = title_yaml("is_not_title_case", "");
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), expected_fail);
}

#[test]
fn title_case_non_alphabetic_cells_pass_both_polarities() {
    let cells: &[Option<&str>] = &[
        Some("   "),
        Some("123"),
        Some("---"),
        Some(""),
        None,
        Some("?!"),
    ];
    let batches = title_batches(cells);
    assert_eq!(
        collect(&Plan::is_title_case("TERM"), &batches),
        ["pass", "pass", "pass", "pass", "pass", "pass"]
    );
    assert_eq!(
        collect(&Plan::is_not_title_case("TERM"), &batches),
        ["pass", "pass", "pass", "pass", "pass", "pass"]
    );
}

#[test]
fn title_case_yaml_rejects_operand_keys() {
    let batches = title_batches(&title_case_cells());
    for (extra, needle) in [
        ("      value: x\n", "value"),
        ("      separator: \"/\"\n", "separator"),
        ("      value_is_literal: true\n", "value_is_literal"),
    ] {
        let yaml = title_yaml("is_title_case", extra);
        let report = eval(&yaml, &batches);
        assert_eq!(
            report.status(),
            ExecutionStatus::Error,
            "{extra}: {:?}",
            report.diagnostic()
        );
        let diagnostic = report.diagnostic().expect("error diagnostic");
        assert!(
            diagnostic
                .path
                .as_deref()
                .is_some_and(|path| path.contains(needle)),
            "{extra}: {:?}",
            diagnostic.path
        );
    }
}

#[test]
fn title_case_boolean_composition() {
    let batches = title_batches(&title_case_cells());
    let yaml = rule(
        "  all:\n    - not:\n        name: TERM\n        operator: is_title_case\n    - any:\n        - name: TERM\n          operator: is_not_title_case\n        - name: TERM\n          operator: is_title_case\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1, 3, 6, 8, 12, 21]);
}

#[test]
fn title_case_non_text_incomplete_missing_skip() {
    let numeric = table(
        schema(&[("TERM", DataType::Int64, true)]),
        vec![("TERM", int64(&[Some(1), Some(2)]))],
    );
    let yaml = title_yaml("is_title_case", "");
    let report = eval(&yaml, &numeric);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);

    let batches = title_batches(&title_case_cells());
    let yaml = rule("  all:\n    - name: MISSING\n      operator: is_not_title_case\n");
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
}

#[test]
fn title_case_mapped_id_text_target() {
    let yaml = format!(
        "Core:\n  Id: TESTRULE30\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Operations:\n  - id: $mapped\n    operator: map\n    map:\n      - USUBJID: A\n        output: Adverse Event\n      - USUBJID: B\n        output: adverse event\n\
         Outcome:\n  Message: value mismatch\n\
         Check:\n  all:\n    - name: $mapped\n      operator: is_not_title_case\n"
    );
    let batches = table(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("TERM", DataType::Utf8, true),
        ]),
        vec![
            ("USUBJID", utf8(&[Some("A"), Some("B"), Some("B"), None])),
            ("TERM", utf8(&[Some("x"), Some("x"), Some("x"), Some("x")])),
        ],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    // Rows 1 and 2 map to the lowercase `adverse event` (not title
    // case, fail); row 0 maps to title case and the unmapped null-key
    // row passes.
    assert_eq!(origins(&report), [1, 2]);
}

// ---------------------------------------------------------------------------
// equals_string_part / does_not_equal_string_part with type_insensitive
// ---------------------------------------------------------------------------

use core_rs::{EqualityConversion, StringOperand};

/// `Text` conversion widens the accepted types: an `Int64` cell
/// formats before the verbatim comparison, so `42` equals the part
/// `ID-42` extracts — a plan without conversion stays `incomplete`
/// on the same input.
#[test]
fn string_part_text_conversion_numeric_columns() {
    let batches = table(
        schema(&[
            ("CODE", DataType::Int64, true),
            ("LABEL", DataType::Utf8, true),
        ]),
        vec![
            ("CODE", int64(&[Some(42), Some(43), None, Some(42)])),
            (
                "LABEL",
                utf8(&[Some("ID-42"), Some("ID-42"), Some("ID-42"), Some("X")]),
            ),
        ],
    );
    let plan = Plan::equals_string_part_with_conversion(
        "CODE",
        "ID-(\\d+)",
        StringOperand::Column("LABEL".to_string()),
        EqualityConversion::Text,
    )
    .unwrap();
    assert_eq!(collect(&plan, &batches), ["fail", "pass", "pass", "pass"]);

    let plain = Plan::equals_string_part(
        "CODE",
        "ID-(\\d+)",
        StringOperand::Column("LABEL".to_string()),
    )
    .unwrap();
    let outcome = plain.collect(Some(&batches), &core_rs::Budget::default());
    assert!(
        outcome.is_err() || matches!(outcome, Err(_)),
        "plain plan must reject Int64"
    );
}

/// `Numeric` conversion compares the cell and the captured part
/// through the exact decimal cast: `"01"` equals the `"1.0"` inside
/// `V1.0`, and leading zeros or trailing zeros normalize away.
#[test]
fn string_part_numeric_conversion() {
    let batches = table(
        schema(&[("V", DataType::Utf8, true)]),
        vec![(
            "V",
            utf8(&[
                Some("01"),
                Some("1"),
                Some("bad"),
                Some("bad"),
                Some("bad"),
                Some(""),
                None,
                Some("2"),
            ]),
        )],
    );
    let operand = |text: &str| StringOperand::Literal(text.to_string());
    // The regex extracts from the literal operand `V<part>`.
    let outcomes_for = |left_check_negated: bool, literal: &str| {
        let plan = if left_check_negated {
            Plan::does_not_equal_string_part_with_conversion(
                "V",
                "V([0-9.]+)",
                operand(literal),
                EqualityConversion::Numeric,
            )
            .unwrap()
        } else {
            Plan::equals_string_part_with_conversion(
                "V",
                "V([0-9.]+)",
                operand(literal),
                EqualityConversion::Numeric,
            )
            .unwrap()
        };
        collect(&plan, &batches)
    };
    // `V1.0` extracts `1.0` — numerically equal to `01` and `1`,
    // unequal to `2`; malformed `bad` is not equal to a valid number;
    // empty and null pass.
    assert_eq!(
        outcomes_for(false, "V1.0"),
        [
            "fail", "fail", "pass", "pass", "pass", "pass", "pass", "pass"
        ]
    );
    assert_eq!(
        outcomes_for(true, "V1.0"),
        [
            "pass", "pass", "fail", "fail", "fail", "pass", "pass", "fail"
        ]
    );
}

/// Two unparseable texts compare equal in the numeric cast — the exact
/// `equal_to(type_insensitive="numeric")` contract — while the
/// non-finite spellings a converted float formats to count as absent.
#[test]
fn string_part_numeric_unparseable_and_non_finite() {
    let batches = table(
        schema(&[("V", DataType::Utf8, true)]),
        vec![("V", utf8(&[Some("bad"), Some("bad")]))],
    );
    // `VX(.*)` has no digit restriction: capture `xyz` / `other` —
    // both unparseable, hence equal to `bad` under the cast.
    for literal in ["Vxyz", "Vother"] {
        let plan = Plan::equals_string_part_with_conversion(
            "V",
            "V(.*)",
            StringOperand::Literal(literal.to_string()),
            EqualityConversion::Numeric,
        )
        .unwrap();
        assert_eq!(collect(&plan, &batches), ["fail", "fail"], "{literal}");
    }

    // A `NaN`/`Infinity` float cell formats to its spelling and
    // counts as absent: pass in both polarities.
    let float_batches = table(
        schema(&[("V", DataType::Float64, true)]),
        vec![(
            "V",
            float64(&[Some(f64::NAN), Some(f64::INFINITY), Some(1.0)]),
        )],
    );
    let plan = Plan::equals_string_part_with_conversion(
        "V",
        "V([0-9.]+)",
        StringOperand::Literal("V1.0".to_string()),
        EqualityConversion::Numeric,
    )
    .unwrap();
    assert_eq!(collect(&plan, &float_batches), ["pass", "pass", "fail"]);
    let plan = Plan::does_not_equal_string_part_with_conversion(
        "V",
        "V([0-9.]+)",
        StringOperand::Literal("V1.0".to_string()),
        EqualityConversion::Numeric,
    )
    .unwrap();
    assert_eq!(collect(&plan, &float_batches), ["pass", "pass", "pass"]);
}

/// The numeric right column converts too: a float `1.0` operand cell
/// formats to `1` — wait, `1.0` — and the regex extracts from that
/// spelling.
#[test]
fn string_part_numeric_right_column() {
    let batches = table(
        schema(&[("V", DataType::Utf8, true), ("N", DataType::Float64, true)]),
        vec![
            ("V", utf8(&[Some("01"), Some("2"), None])),
            ("N", float64(&[Some(1.0), Some(1.0), Some(1.0)])),
        ],
    );
    let plan = Plan::equals_string_part_with_conversion(
        "V",
        "([0-9.]+)",
        StringOperand::Column("N".to_string()),
        EqualityConversion::Numeric,
    )
    .unwrap();
    assert_eq!(collect(&plan, &batches), ["fail", "pass", "pass"]);
}

/// YAML `type_insensitive` flows into the string-part operators;
/// other string operators keep rejecting it.
#[test]
fn string_part_yaml_type_insensitive() {
    let batches = table(
        schema(&[("V", DataType::Utf8, true)]),
        vec![("V", utf8(&[Some("01"), Some("1"), Some("2")]))],
    );
    let yaml = rule(
        "  all:\n    - name: V\n      operator: equals_string_part\n      value: V1.0\n      regex: \"V([0-9.]+)\"\n      type_insensitive: numeric",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(origins(&report), [0, 1]);

    let yaml = rule(
        "  all:\n    - name: V\n      operator: does_not_equal_string_part\n      value: V1.0\n      regex: \"V([0-9.]+)\"\n      type_insensitive: true",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // Text conversion is verbatim: `01` and `1` both differ from
    // the extracted `1.0`, so every row fails.
    assert_eq!(origins(&report), [0, 1, 2]);

    // A numeric YAML literal decodes by spelling and converts.
    let yaml = rule(
        "  all:\n    - name: V\n      operator: equals_string_part\n      value: 01.0\n      regex: \"(.*)\"\n      type_insensitive: numeric",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(origins(&report), [0, 1]);

    for operator in ["non_empty", "starts_with", "contains", "is_title_case"] {
        let yaml = rule(&format!(
            "  all:\n    - name: V\n      operator: {operator}\n      type_insensitive: true"
        ));
        let report = eval(&yaml, &batches);
        assert_ne!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{operator} must reject type_insensitive"
        );
    }
}

/// Converted string-part leaves compose in Boolean logic, skip a
/// missing column, and reject a non-convertible type.
#[test]
fn string_part_conversion_edges() {
    let batches = table(
        schema(&[("V", DataType::Utf8, true)]),
        vec![("V", utf8(&[Some("01"), Some("2")]))],
    );
    let yaml = rule(
        "  all:\n    - not:\n        name: V\n        operator: equals_string_part\n        value: V1.0\n        regex: \"V([0-9.]+)\"\n        type_insensitive: numeric\n",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1]);

    let yaml = rule(
        "  all:\n    - name: MISSING\n      operator: equals_string_part\n      value: V1.0\n      regex: \"V([0-9.]+)\"\n      type_insensitive: numeric",
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    let bool_batches = table(
        schema(&[("V", DataType::Boolean, true)]),
        vec![(
            "V",
            std::sync::Arc::new(arrow_array::BooleanArray::from(vec![Some(true)])) as ArrayRef,
        )],
    );
    let yaml = rule(
        "  all:\n    - name: V\n      operator: equals_string_part\n      value: V1.0\n      regex: \"V([0-9.]+)\"\n      type_insensitive: numeric",
    );
    let report = eval(&yaml, &bool_batches);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

//! Public acceptance tests for the substring operators:
//! `contains`/`does_not_contain` — a `%`-wrapped LIKE needle against
//! each cell — and the reverse `is_not_substring_of`, where the cell
//! is itself the needle and must appear inside a candidate.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, EvaluationError, ExecutionStatus, Plan, Rule,
    RuleOperation, Scope, Sensitivity, StringOperand, evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// The minimal adopted-rule envelope shared by the YAML cases.
fn rule(check: &str, scope: &str, sensitivity: &str, outputs: &[&str]) -> String {
    let outputs_yaml = if outputs.is_empty() {
        String::new()
    } else {
        format!("  Output Variables: [{}]\n", outputs.join(", "))
    };
    format!(
        "Core:\n  Id: TESTRULE05\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: {sensitivity}\n\
         {scope}\
         Outcome:\n  Message: value mismatch\n{outputs_yaml}\
         Check:\n{check}"
    )
}

fn scope_all() -> String {
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n".to_string()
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

fn one_column_table(name: &str, values: &[Option<&str>]) -> Vec<RecordBatch> {
    table(
        schema(&[(name, DataType::Utf8, true)]),
        vec![(name, utf8(values))],
    )
}

// ---------------------------------------------------------------------------
// `contains` / `does_not_contain` — the `%`-wrapped LIKE needle
// ---------------------------------------------------------------------------

/// `contains` `A_B` — `_` matches exactly one Unicode scalar, a
/// newline included; null and empty cells pass. The needle is
/// compiled once for the fixed literal.
#[test]
fn contains_like_pattern() {
    let cells = &[
        Some("ACB"),
        Some("A_B"),
        Some("AéB"),
        Some("A\nB"),
        Some("AééB"),
        Some(""),
        None,
    ];
    let expected = ["fail", "fail", "fail", "fail", "pass", "pass", "pass"];
    for large in [false, true] {
        let data_type = if large {
            DataType::LargeUtf8
        } else {
            DataType::Utf8
        };
        let column = if large {
            large_utf8(cells)
        } else {
            utf8(cells)
        };
        let batches = table(schema(&[("V", data_type, true)]), vec![("V", column)]);
        let outcome = Plan::contains("V", StringOperand::Literal("A_B".to_string()))
            .collect(Some(&batches), &Budget::default())
            .unwrap();
        assert_eq!(tags(&outcome), expected, "large={large}");
    }
}

/// Escapes and wildcards: `\_` and `\%` are literal, `%` matches any
/// run, and a trailing backslash escapes the appended `%` so the
/// needle ends in a literal `%`.
#[test]
fn contains_escapes_and_wildcards() {
    let cases: &[(&str, &[Option<&str>], &[&str])] = &[
        (
            "A\\_B",
            &[Some("A_B"), Some("ACB"), Some("XA_BZ")],
            &["fail", "pass", "fail"],
        ),
        (
            "A\\%B",
            &[Some("A%B"), Some("AxB"), Some("ZA%B")],
            &["fail", "pass", "fail"],
        ),
        (
            "A%B",
            &[Some("AB"), Some("AxyzB"), Some("AC")],
            &["fail", "fail", "pass"],
        ),
        (
            "A\\",
            &[Some("A%"), Some("ZA%"), Some("ZA%Z")],
            &["fail", "fail", "pass"],
        ),
    ];
    for (needle, cells, expected) in cases {
        let batches = one_column_table("V", cells);
        let outcome = Plan::contains("V", StringOperand::Literal((*needle).to_string()))
            .collect(Some(&batches), &Budget::default())
            .unwrap();
        assert_eq!(tags(&outcome), *expected, "needle {needle:?}");
    }
}

/// `does_not_contain` is the exact complement, and a comparison that
/// cannot run — a null or empty cell or needle — fails.
#[test]
fn does_not_contain_fails_unmatched() {
    let cells = &[Some("ACB"), Some("AééB"), Some(""), None];
    let batches = one_column_table("V", cells);
    let outcome = Plan::does_not_contain("V", StringOperand::Literal("A_B".to_string()))
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["pass", "fail", "fail", "fail"]);

    // An empty literal needle never matches: `contains` passes every
    // row and `does_not_contain` fails every row.
    let outcome = Plan::contains("V", StringOperand::Literal(String::new()))
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["pass", "pass", "pass", "pass"]);
    let outcome = Plan::does_not_contain("V", StringOperand::Literal(String::new()))
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["fail", "fail", "fail", "fail"]);
}

/// A column needle compiles per row; a null or empty needle cell
/// leaves the row uncomparable. `Utf8` and `LargeUtf8` mix across
/// two batches and an empty batch.
#[test]
fn contains_column_needle() {
    let table_schema = schema(&[
        ("V", DataType::Utf8, true),
        ("NEEDLE", DataType::LargeUtf8, true),
    ]);
    let batches = vec![
        batch(
            table_schema.clone(),
            vec![
                ("V", utf8(&[Some("ALPHA"), Some("BETA")])),
                ("NEEDLE", large_utf8(&[Some("PH"), Some("%A%")])),
            ],
        ),
        batch(
            table_schema.clone(),
            vec![("V", utf8(&[])), ("NEEDLE", large_utf8(&[]))],
        ),
        batch(
            table_schema.clone(),
            vec![
                ("V", utf8(&[Some("A"), Some(""), None])),
                ("NEEDLE", large_utf8(&[Some("A_"), Some("X"), Some("B")])),
            ],
        ),
    ];
    // Rows: "ALPHA" holds "PH"; "BETA" holds "A"; "A" cannot hold the
    // two-character "A_"; "" and null pass without comparing.
    let outcome = Plan::contains("V", StringOperand::Column("NEEDLE".to_string()))
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["fail", "fail", "pass", "pass", "pass"]);
}

/// The needle's per-row step budget bounds the greedy scan: a ~1k
/// `a` needle with a wrong suffix against a ~2k `a` candidate
/// backtracks past the limit without a huge allocation, and the
/// failure releases its reservations.
#[test]
fn like_step_limit_rejects_and_releases() {
    let text = "a".repeat(2048);
    let needle = "a".repeat(1024) + "b";
    let batches = one_column_table("V", &[Some(needle.as_str())]);
    let budget = Budget::default();
    let report = Plan::is_not_substring_of("V", StringOperand::Literal(text))
        .collect(Some(&batches), &budget);
    assert!(
        matches!(report, Err(EvaluationError::Backend { .. })),
        "expected a Backend step-limit error"
    );
    assert_eq!(budget.usage(), (0, 0), "reservations release on failure");
}

// ---------------------------------------------------------------------------
// `is_not_substring_of` — the cell is the needle
// ---------------------------------------------------------------------------

/// `FATESTCD` against fixed candidates `["SYSBP", ""]`: `SYS` and the
/// one-wildcard `SY_` appear inside `SYSBP` (pass); `SYSBP!`, null,
/// and `""` do not (fail). The empty candidate is skipped.
#[test]
fn reverse_fixed_values() {
    let batches = one_column_table(
        "FATESTCD",
        &[Some("SYS"), Some("SY_"), Some("SYSBP!"), None, Some("")],
    );
    let outcome =
        Plan::is_not_substring_of_values("FATESTCD", vec!["SYSBP".to_string(), String::new()])
            .collect(Some(&batches), &Budget::default())
            .unwrap();
    assert_eq!(tags(&outcome), ["pass", "pass", "fail", "fail", "fail"]);

    // An empty fixed list fails every row — admissible directly.
    let outcome = Plan::is_not_substring_of_values("FATESTCD", vec![])
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["fail", "fail", "fail", "fail", "fail"]);
}

/// The scalar candidate can be another column's cell — the opposite
/// direction of the fixed list: the operand supplies the container.
#[test]
fn reverse_column_candidate() {
    let table_schema = schema(&[
        ("FATESTCD", DataType::Utf8, true),
        ("REFTXT", DataType::Utf8, true),
    ]);
    let batches = table(
        table_schema,
        vec![
            (
                "FATESTCD",
                utf8(&[Some("SYS"), Some("SYSBP!"), Some("SYS"), None]),
            ),
            (
                "REFTXT",
                utf8(&[Some("SYSBP"), Some("SYSBP"), Some(""), Some("SYSBP")]),
            ),
        ],
    );
    let outcome =
        Plan::is_not_substring_of("FATESTCD", StringOperand::Column("REFTXT".to_string()))
            .collect(Some(&batches), &Budget::default())
            .unwrap();
    // "SYS" ⊆ "SYSBP"; "SYSBP!" ⊄ "SYSBP"; "SYS" with an empty
    // candidate fails; a null cell fails.
    assert_eq!(tags(&outcome), ["pass", "fail", "fail", "fail"]);

    // An absent operand column is not an error: every row skips.
    let outcome = Plan::is_not_substring_of("FATESTCD", StringOperand::Column("GONE".to_string()))
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["skip", "skip", "skip", "skip"]);
}

/// Literal candidates are compared verbatim — a `$` text stays a
/// candidate and whitespace is never trimmed.
#[test]
fn literal_candidates_keep_dollar_and_whitespace() {
    let batches = one_column_table("V", &[Some("$x"), Some("$xyz"), None]);
    let outcome = Plan::is_not_substring_of("V", StringOperand::Literal("$xx".to_string()))
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    // "$x" ⊆ "$xx"; "$xyz" ⊄ "$xx"; null fails.
    assert_eq!(tags(&outcome), ["pass", "fail", "fail"]);

    let batches = one_column_table("V", &[Some("SYS"), Some("XY"), Some(" SYS")]);
    let outcome = Plan::is_not_substring_of("V", StringOperand::Literal(" SYS ".to_string()))
        .collect(Some(&batches), &Budget::default())
        .unwrap();
    // "SYS" ⊆ " SYS "; "XY" ⊄; " SYS" ⊆ " SYS ".
    assert_eq!(tags(&outcome), ["pass", "fail", "pass"]);
}

/// A symbolic `is_not_substring_of` leaf outside a rule is an
/// `InvalidDefinition` before any input — same refusal as a symbolic
/// membership leaf, including for typed empty input.
#[test]
fn symbolic_leaf_rejects_direct_collect() {
    let plan = Plan::is_not_substring_of_operation("V", "$s");
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    let empty = batch(
        schema(&[("V", DataType::Utf8, true)]),
        vec![("V", utf8(&[]))],
    );
    assert!(matches!(
        plan.collect(Some(&[empty]), &Budget::default()),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

// ---------------------------------------------------------------------------
// YAML leaves
// ---------------------------------------------------------------------------

/// A YAML `contains` leaf: `value_is_literal` marks the needle a
/// literal, so `DSTERM` cells holding `INFORMED CONSENT` fail —
/// case-sensitively, whitespace preserved.
#[test]
fn yaml_contains_domain_case() {
    let yaml = rule(
        "  all:\n    - name: DSTERM\n      operator: contains\n      value: INFORMED CONSENT\n      value_is_literal: true\n",
        &scope_all(),
        "Record",
        &["DSTERM"],
    );
    let batches = one_column_table(
        "DSTERM",
        &[
            Some("SUBJECT WITHDREW INFORMED CONSENT"),
            Some("informed consent"),
            Some("ADVERSE EVENT"),
            Some(""),
            None,
        ],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

/// Unflagged `value` text resolves as a column name for `contains`,
/// so `value: NEEDLE` reads the needle from the `NEEDLE` column.
#[test]
fn yaml_contains_column_needle() {
    let yaml = rule(
        "  all:\n    - name: DSTERM\n      operator: contains\n      value: NEEDLE\n",
        &scope_all(),
        "Record",
        &["DSTERM"],
    );
    let table_schema = schema(&[
        ("DSTERM", DataType::Utf8, true),
        ("NEEDLE", DataType::Utf8, true),
    ]);
    let batches = table(
        table_schema,
        vec![
            (
                "DSTERM",
                utf8(&[
                    Some("INFORMED CONSENT OBTAINED"),
                    Some("ADVERSE EVENT"),
                    None,
                ]),
            ),
            (
                "NEEDLE",
                utf8(&[Some("CONSENT"), Some("INFORMED"), Some("X")]),
            ),
        ],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

/// A YAML `is_not_substring_of` list and a literal-flag `$` text:
/// the pinned `FATESTCD ⊄ [SYSBP, ""]` outcome.
#[test]
fn yaml_reverse_list_and_literal_flag() {
    let yaml = rule(
        "  all:\n    - name: FATESTCD\n      operator: is_not_substring_of\n      value: [SYSBP, '']\n",
        &scope_all(),
        "Record",
        &["FATESTCD"],
    );
    let batches = one_column_table(
        "FATESTCD",
        &[Some("SYS"), Some("SY_"), Some("SYSBP!"), None, Some("")],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [2, 3, 4]);

    // `value_is_literal` keeps `$xx` a literal candidate — `"$x"`
    // appears inside it and passes.
    let yaml = rule(
        "  all:\n    - name: V\n      operator: is_not_substring_of\n      value: $xx\n      value_is_literal: true\n",
        &scope_all(),
        "Record",
        &[],
    );
    let batches = one_column_table("V", &[Some("$x"), Some("yy")]);
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1]);
}

// ---------------------------------------------------------------------------
// `is_not_substring_of` over a `distinct` set — YAML and code-built
// ---------------------------------------------------------------------------

/// The YAML rule: `FATESTCD` cells must appear inside some `DSTERM`
/// value from the grouped-less `DS` `distinct`.
const SUBSTRING_RULE: &str = r#"Check:
  all:
    - name: FATESTCD
      operator: is_not_substring_of
      value: $term_list
Core:
  Id: TESTRULE06
  Status: Draft
  Version: '1'
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Operations:
  - domain: DS
    id: $term_list
    name: DSTERM
    operator: distinct
Outcome:
  Message: FATESTCD is not a substring of any DSTERM value
  Output Variables:
    - FATESTCD
Rule Type: Record Data
Scope:
  Classes:
    Include: [ALL]
  Domains:
    Include: [ALL]
Sensitivity: Record
"#;

fn fa_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("fa-id")
        .with_domain("FA")
        .with_class("FINDINGS")
}

fn ds_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ds-id").with_domain("DS")
}

fn map_loader<'a>(
    tables: &'a HashMap<String, Vec<RecordBatch>>,
    calls: &'a RefCell<Vec<String>>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + 'a {
    move |id| {
        calls.borrow_mut().push(id.to_string());
        Ok(tables.get(id).cloned())
    }
}

/// `SYS`/`DIA` appear inside the `DSTERM` set `{"SYSBP", "DIABP"}`;
/// `SYSBP!`, `X`, null, and `""` are findings at rows 1, 3, 4, 5.
#[test]
fn yaml_reverse_operation_set() {
    let inventory = [fa_entry(), ds_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "ds-id".to_string(),
        one_column_table("DSTERM", &[Some("SYSBP"), Some("DIABP"), None]),
    );
    tables.insert(
        "fa-id".to_string(),
        one_column_table(
            "FATESTCD",
            &[
                Some("SYS"),
                Some("SYSBP!"),
                Some("DIA"),
                Some("X"),
                None,
                Some(""),
            ],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(
            SUBSTRING_RULE,
            &inventory,
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap(),
        "fa-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [1, 3, 4, 5]);
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "ds-id")
            .count(),
        1,
        "the distinct source loads once"
    );
}

/// The code-built sibling binds the same set leaf and reports the
/// same rows — through `bind_plan_names`, never reusing the symbolic
/// leaf.
#[test]
fn code_built_reverse_operation_set() {
    let rule = Rule::record_data(
        Plan::all([Plan::is_not_substring_of_operation(
            "FATESTCD",
            "$term_list",
        )]),
        "FATESTCD is not a substring of any DSTERM value",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::distinct("$term_list", "DSTERM", None).with_domain("DS"),
    ])
    .with_output_variables(vec!["FATESTCD".to_string()])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["ALL".to_string()])
            .with_domains_include(vec!["ALL".to_string()]),
    );
    let inventory = [fa_entry(), ds_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "ds-id".to_string(),
        one_column_table("DSTERM", &[Some("SYSBP"), Some("DIABP"), None]),
    );
    tables.insert(
        "fa-id".to_string(),
        one_column_table(
            "FATESTCD",
            &[
                Some("SYS"),
                Some("SYSBP!"),
                Some("DIA"),
                Some("X"),
                None,
                Some(""),
            ],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let report = select(
        rule.evaluate_on_submission(&inventory, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "fa-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [1, 3, 4, 5]);
}

/// The `Operations` block sits beside the check inside the same
/// envelope — top-level key order does not matter.
fn rule_with_operations(check: &str, operations: &str) -> String {
    format!("{}{operations}", rule(check, &scope_all(), "Record", &[]))
}

/// The lazy single-dataset path with no inventory — the panic loader
/// proves definition-level rejections never reach a load.
fn eval_no_inventory(yaml: &str) -> TestReport {
    evaluate_yaml_loader(
        yaml,
        "fa-id",
        Some("FA"),
        Some("FINDINGS"),
        &Budget::default(),
        panic_batches,
    )
    .unwrap()
}

/// Definition-level rejections never call the loader: a set id
/// pointing at a `record_count`, an undefined id, and an empty
/// `value` list all return before load.
#[test]
fn reverse_set_rejections_skip_loading() {
    // A `record_count` id is not a set.
    let yaml = rule_with_operations(
        "  all:\n    - name: FATESTCD\n      operator: is_not_substring_of\n      value: $c\n",
        "Operations:\n  - id: $c\n    operator: record_count\n",
    );
    assert_eq!(eval_no_inventory(&yaml).status(), ExecutionStatus::Error);

    // An undefined id is an error even beside a valid operation.
    let yaml = rule_with_operations(
        "  all:\n    - name: FATESTCD\n      operator: is_not_substring_of\n      value: $missing\n",
        "Operations:\n  - domain: DS\n    id: $s\n    name: DSTERM\n    operator: distinct\n",
    );
    assert_eq!(eval_no_inventory(&yaml).status(), ExecutionStatus::Error);

    // An empty `value` list is a definition error before load.
    let yaml = rule(
        "  all:\n    - name: FATESTCD\n      operator: is_not_substring_of\n      value: []\n",
        &scope_all(),
        "Record",
        &[],
    );
    assert_eq!(eval_no_inventory(&yaml).status(), ExecutionStatus::Error);
}

/// A loader that must never run — rejected definitions and
/// out-of-scope datasets never touch it.
fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("the loader must not run on this path")
}

/// Code-built rejections mirror the YAML decoder: a set id that is
/// not `$`-shaped and an empty fixed `values` list are errors before
/// any table loads. A set leaf under Dataset sensitivity now
/// evaluates — its missing source reports `incomplete`.
#[test]
fn code_built_reverse_rejections() {
    let scope = || {
        Scope::default()
            .with_classes_include(vec!["ALL".to_string()])
            .with_domains_include(vec!["ALL".to_string()])
    };
    let errors = [
        // `$` missing from the id.
        Rule::record_data(
            Plan::all([Plan::is_not_substring_of_operation("FATESTCD", "term_list")]),
            "msg",
            Sensitivity::Record,
        )
        .with_operations(vec![
            RuleOperation::distinct("$term_list", "DSTERM", None).with_domain("DS"),
        ])
        .with_scope(scope()),
        // An empty fixed candidate list is invalid inside a rule.
        Rule::record_data(
            Plan::all([Plan::is_not_substring_of_values("FATESTCD", vec![])]),
            "msg",
            Sensitivity::Record,
        )
        .with_scope(scope()),
    ];
    for (index, rule) in errors.iter().enumerate() {
        let report = rule
            .evaluate_on_submission(&[fa_entry()], &Budget::default(), never)
            .unwrap();
        assert_eq!(report.status(), ExecutionStatus::Error, "case {index}");
    }

    // A set leaf under Dataset sensitivity evaluates at the declared
    // grain. The one-entry submission is the real inventory, so the
    // absent DS source makes the leaf indeterminate, so the target rows
    // skip; the in-scope target still loads for the target-side preflight.
    let rule = Rule::record_data(
        Plan::all([Plan::is_not_substring_of_operation(
            "FATESTCD",
            "$term_list",
        )]),
        "msg",
        Sensitivity::Dataset,
    )
    .with_operations(vec![
        RuleOperation::distinct("$term_list", "DSTERM", None).with_domain("DS"),
    ])
    .with_scope(scope());
    let tables = HashMap::from([(
        "fa-id".to_string(),
        one_column_table("FATESTCD", &[Some("SYS")]),
    )]);
    let calls = RefCell::new(Vec::new());
    let submission = rule
        .evaluate_on_submission(
            &[fa_entry()],
            &Budget::default(),
            map_loader(&tables, &calls),
        )
        .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    assert_eq!(calls.borrow().as_slice(), ["fa-id"]);
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

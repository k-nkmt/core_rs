use super::*;

#[test]
fn unbound_prefix_suffix_metadata_operands_are_invalid_definitions() {
    let budget = Budget::default();
    for predicate in [
        StringPredicate::Prefix {
            width: 2,
            negated: true,
            operand: StringOperand::Metadata("$operand".to_string()).into(),
        },
        StringPredicate::Suffix {
            width: 3,
            negated: false,
            operand: StringOperand::Metadata("$operand".to_string()).into(),
        },
    ] {
        let mut like = 0;
        let error = predicate
            .holds(Some("APDUR"), None, &budget, &mut like)
            .expect_err("an unbound metadata operand must not fold to a row outcome");
        assert!(
            matches!(error, EvaluationError::InvalidDefinition { .. }),
            "{error:?}"
        );
    }
}

fn positional_list(lists: &[Option<&[&str]>]) -> ListArray {
    let mut builder =
        arrow_array::builder::ListBuilder::new(arrow_array::builder::StringBuilder::new());
    for list in lists {
        match list {
            Some(values) => {
                for value in values.iter() {
                    builder.values().append_value(value);
                }
                builder.append(true);
            }
            None => builder.append(false),
        }
    }
    builder.finish()
}

fn positional_scan(
    mode: RowListPredicate,
    list: Option<&[&str]>,
    needle: Option<&str>,
) -> RowOutcome {
    let list = positional_list(&[list]);
    let needle = StringArray::from(vec![needle]);
    let check = StringCheck::new(
        "$parts".to_string(),
        StringPredicate::RowPositionList {
            mode,
            value_column: Some("CELL".to_string()),
        },
    );
    check
        .codes(&list, Some(&needle), &Budget::default())
        .expect("positional scan")[0]
}

#[test]
fn positional_membership_matches_the_split_truth_table() {
    let lists: &[Option<&[&str]>] = &[None, Some(&[]), Some(&[""]), Some(&["A", ""]), Some(&["A"])];
    for (row, list) in lists.iter().enumerate() {
        for needle in [None, Some(""), Some("A"), Some("B")] {
            let member = matches!(needle, Some("A"))
                && matches!(list, Some(values) if values.contains(&"A"));
            let expected_not = if list.is_none() {
                RowOutcome::Skip
            } else if member {
                RowOutcome::Pass
            } else {
                RowOutcome::Fail
            };
            assert_eq!(
                positional_scan(RowListPredicate::NotContainedBy, *list, needle),
                expected_not,
                "not_contained row {row} needle {needle:?}"
            );
            let expected_positive = if list.is_none() {
                RowOutcome::Skip
            } else if member {
                RowOutcome::Fail
            } else {
                RowOutcome::Pass
            };
            assert_eq!(
                positional_scan(RowListPredicate::ContainedBy, *list, needle),
                expected_positive,
                "contained row {row} needle {needle:?}"
            );
        }
    }
}

fn positional_containment_scan(mode: RowListPredicate, list: Option<&[&str]>) -> RowOutcome {
    let list = positional_list(&[list]);
    let check = StringCheck::new(
        "$parts".to_string(),
        StringPredicate::RowPositionList {
            mode,
            value_column: None,
        },
    );
    check
        .codes(&list, None, &Budget::default())
        .expect("positional scan")[0]
}

#[test]
fn positional_literal_containment_matches_the_split_truth_table() {
    let lists: &[Option<&[&str]>] = &[None, Some(&[]), Some(&[""]), Some(&["A", ""]), Some(&["A"])];
    for literal in ["", "A", "B"] {
        for list in lists {
            let contained = list.is_some_and(|values| values.contains(&literal));
            let expected_contains = if list.is_none() {
                RowOutcome::Skip
            } else if contained {
                RowOutcome::Fail
            } else {
                RowOutcome::Pass
            };
            assert_eq!(
                positional_containment_scan(
                    RowListPredicate::Contains {
                        literal: literal.to_string(),
                        case_insensitive: false,
                    },
                    *list
                ),
                expected_contains,
                "contains {literal:?} list {list:?}"
            );
            let expected_does_not = if list.is_none() {
                RowOutcome::Skip
            } else if contained {
                RowOutcome::Pass
            } else {
                RowOutcome::Fail
            };
            assert_eq!(
                positional_containment_scan(
                    RowListPredicate::DoesNotContain {
                        literal: literal.to_string(),
                        case_insensitive: false,
                    },
                    *list
                ),
                expected_does_not,
                "does_not_contain {literal:?} list {list:?}"
            );
        }
    }
}

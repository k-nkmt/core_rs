use super::*;
use arrow_array::{ArrayRef, Int64Array, LargeStringArray, StringArray, StringViewArray};
use arrow_schema::{Field, Schema};
use std::sync::Arc;

fn selected_maxima_source() -> (Arc<Schema>, Vec<RecordBatch>) {
    let schema = Arc::new(Schema::new(vec![
        Field::new("unicode", DataType::Utf8, true),
        Field::new("empty", DataType::LargeUtf8, true),
        Field::new("nulls", DataType::Utf8, true),
        Field::new("numeric", DataType::Int64, true),
        Field::new("view", DataType::Utf8View, true),
        Field::new("unselected", DataType::Utf8, true),
        Field::new("", DataType::Utf8, true),
    ]));
    let batch = |unicode: Vec<Option<&str>>,
                 empty: Vec<Option<&str>>,
                 nulls: Vec<Option<&str>>,
                 numeric: Vec<Option<i64>>,
                 view: Vec<Option<&str>>,
                 unselected: Vec<Option<&str>>,
                 empty_name: Vec<Option<&str>>| {
        RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(StringArray::from(unicode)) as ArrayRef,
                Arc::new(LargeStringArray::from(empty)) as ArrayRef,
                Arc::new(StringArray::from(nulls)) as ArrayRef,
                Arc::new(Int64Array::from(numeric)) as ArrayRef,
                Arc::new(StringViewArray::from(view)) as ArrayRef,
                Arc::new(StringArray::from(unselected)) as ArrayRef,
                Arc::new(StringArray::from(empty_name)) as ArrayRef,
            ],
        )
        .unwrap()
    };
    let batches = vec![
        batch(
            vec![Some("x"), None],
            vec![Some(""), Some("")],
            vec![None, None],
            vec![Some(1), None],
            vec![Some("é"), Some("ab")],
            vec![Some("unselected-long"), Some("unselected-long")],
            vec![Some("ab"), Some("cd")],
        ),
        batch(
            vec![Some("a日b")],
            vec![Some("")],
            vec![None],
            vec![Some(2)],
            vec![Some("")],
            vec![Some("unselected-even-longer")],
            vec![Some("abcde")],
        ),
    ];
    (schema, batches)
}

/// The selected-field producer folds Unicode scalar counts across
/// every batch, keeps empty text as real zero and null/non-text as
/// typed null, keys the empty field name instead of applying the
/// global aggregate's empty-key skip, and never measures unselected
/// fields.
#[test]
fn selected_field_maxima_key_every_selected_field_exactly() {
    let (_schema, batches) = selected_maxima_source();
    let values =
        selected_variable_value_length_maxima(&batches, &[0, 1, 2, 3, 4, 6], &Budget::default())
            .unwrap();

    assert_eq!(values.get("unicode"), Some(Some(3)));
    assert_eq!(values.get("empty"), Some(Some(0)));
    assert_eq!(values.get("nulls"), Some(None));
    assert_eq!(values.get("numeric"), Some(None));
    assert_eq!(values.get("view"), Some(Some(2)));
    assert_eq!(values.get(""), Some(Some(5)));
    assert_eq!(values.get("unselected"), None);
    assert_eq!(values.values().len(), 6);
}

/// Physical field names lower to exact case-sensitive keys without
/// normalization or collision folding.
#[test]
fn selected_field_maxima_preserve_case_sensitive_names() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("Aa", DataType::Utf8, true),
        Field::new("aa", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec![Some("x")])) as ArrayRef,
                Arc::new(StringArray::from(vec![Some("bbbb")])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let values =
        selected_variable_value_length_maxima(&batches, &[0, 1], &Budget::default()).unwrap();
    assert_eq!(values.get("Aa"), Some(Some(1)));
    assert_eq!(values.get("aa"), Some(Some(4)));
    assert_eq!(values.get("AA"), None);
}

/// Zero-row inputs still register selected keys with typed-null
/// measurements; selecting no fields produces an empty keyed result.
#[test]
fn selected_field_maxima_zero_rows_and_empty_selection() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("text", DataType::Utf8, true),
        Field::new("numeric", DataType::Int64, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(Vec::<Option<&str>>::new())) as ArrayRef,
                Arc::new(Int64Array::from(Vec::<Option<i64>>::new())) as ArrayRef,
            ],
        )
        .unwrap(),
    ];

    let values =
        selected_variable_value_length_maxima(&batches, &[0, 1], &Budget::default()).unwrap();
    assert_eq!(values.get("text"), Some(None));
    assert_eq!(values.get("numeric"), Some(None));
    assert_eq!(values.values().len(), 2);

    let empty = selected_variable_value_length_maxima(&batches, &[], &Budget::default()).unwrap();
    assert!(empty.values().is_empty());
}

/// Key copying is charged to the result budget for the result's
/// lifetime. Working and result failures release both pools.
#[test]
fn selected_field_maxima_budget_failure_and_release() {
    let (_schema, batches) = selected_maxima_source();
    let selected = [0, 1, 2, 3, 4, 6];

    let unlimited = Budget::default();
    let values = selected_variable_value_length_maxima(&batches, &selected, &unlimited).unwrap();
    let needed = unlimited.usage().1;
    assert!(needed > 0);
    assert_eq!(unlimited.usage().0, 0);
    drop(values);
    assert_eq!(unlimited.usage(), (0, 0));

    let exact = Budget::new(None, Some(needed));
    assert!(selected_variable_value_length_maxima(&batches, &selected, &exact).is_ok());
    drop(exact);
    let below = Budget::new(None, Some(needed - 1));
    assert!(matches!(
        selected_variable_value_length_maxima(&batches, &selected, &below),
        Err(EvaluationError::CapacityExceeded {
            resource: crate::core::error::CapacityResource::ResultSet,
            ..
        })
    ));
    assert_eq!(below.usage(), (0, 0));

    let no_working = Budget::new(Some(0), None);
    assert!(matches!(
        selected_variable_value_length_maxima(&batches, &selected, &no_working),
        Err(EvaluationError::CapacityExceeded {
            resource: crate::core::error::CapacityResource::WorkingSet,
            ..
        })
    ));
    assert_eq!(no_working.usage(), (0, 0));
}

/// Raw duplicate field names remain an input-validation failure:
/// the lane producer never guesses which physical field a key
/// represents.
#[test]
fn selected_field_maxima_rejects_duplicate_source_names() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("same", DataType::Utf8, true),
        Field::new("same", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec![Some("a")])) as ArrayRef,
                Arc::new(StringArray::from(vec![Some("bb")])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    assert!(matches!(
        selected_variable_value_length_maxima(&batches, &[0], &Budget::default()),
        Err(EvaluationError::AmbiguousColumn { .. })
    ));
}

impl VariableLengthValues {
    /// Builds an owned keyed map with producer-controlled keys for
    /// consumption-seam tests. Unlike the aggregate scan, this helper
    /// preserves an empty key when the input contains one; callers use
    /// it to prove projection lookup never imposes producer-specific
    /// key filtering. The copy is reserved before allocation.
    pub(crate) fn from_keyed_entries_for_tests(
        entries: &[(&str, Option<i64>)],
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        let key_bytes = entries
            .iter()
            .try_fold(0usize, |bytes, (name, _)| checked_add(bytes, name.len()))?;
        let bytes = keyed_values_result_bytes(entries.len(), key_bytes)?;
        let permit = budget.reserve_result_owned(bytes)?;
        let values = entries
            .iter()
            .map(|(name, value)| ((*name).to_string(), *value))
            .collect();
        Ok(Self {
            values,
            _permit: permit,
        })
    }
}

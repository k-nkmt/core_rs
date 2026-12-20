//! The MedDRA version check behind
//! `is_not_latest_available_external_dictionary_version`: one text
//! cell supplies the study start date, the declared version a literal,
//! a per-row column, or a bound dictionary-version operation result.
//! No dictionary is needed — the fixed release-date table drives the
//! comparison.

use super::{meddra_version_outcome, parse_study_start_date};
use crate::core::error::EvaluationError;
use crate::core::outcome::RowOutcome;
use arrow_array::{Array, LargeStringArray, StringArray};
use arrow_schema::DataType;
use chrono::NaiveDate;

/// Where an `is_not_latest_available_external_dictionary_version`
/// leaf's declared MedDRA version comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeddraVersionOperand {
    /// A literal version text (`"29.0"`).
    Literal(String),
    /// A per-row version column, resolved against the table.
    Column(String),
    /// A declared dictionary-version operation's `$id`, bound to its
    /// literal inside a rule.
    Operation(String),
}

/// The `is_not_latest_available_external_dictionary_version` leaf:
/// `name` is the start-date text column, `version` the declared
/// MedDRA version operand, and `applicability` — inferred from the
/// rule's guard comparison, never hardcoded — restricts parsing to
/// the rows the guard names (`Some((column, expected_text))`).
#[derive(Debug, Clone)]
pub(crate) struct MeddraVersionCheck {
    name: String,
    version: MeddraVersionOperand,
    applicability: Option<(String, String)>,
}

impl MeddraVersionCheck {
    /// Builds the leaf: a blank literal version or a malformed
    /// operation id is `InvalidDefinition`.
    pub(crate) fn new(
        name: String,
        version: MeddraVersionOperand,
    ) -> Result<Self, EvaluationError> {
        match &version {
            MeddraVersionOperand::Literal(text) if text.trim().is_empty() => {
                return Err(EvaluationError::InvalidDefinition {
                    reason: "a MedDRA version literal must not be empty".to_string(),
                });
            }
            MeddraVersionOperand::Operation(id) if !id.starts_with('$') => {
                return Err(EvaluationError::InvalidDefinition {
                    reason: format!("dictionary version id {id:?} must be a $id reference"),
                });
            }
            _ => {}
        }
        Ok(Self {
            name,
            version,
            applicability: None,
        })
    }

    /// The inferred applicability guard — `(guard column, expected
    /// text)` — attached by the plan binding when the rule's root
    /// `all` group carries a matching equality comparison.
    pub(crate) fn with_applicability(mut self, column: String, expected: String) -> Self {
        self.applicability = Some((column, expected));
        self
    }

    /// Binds a symbolic `version` operation operand to the evaluated
    /// text — `Ok(false)` when the operand is not symbolic; a
    /// declared id with no resolved text surfaces as `Err(id)`.
    pub(crate) fn bind_version<'a>(
        &mut self,
        text: impl FnOnce(&str) -> Option<&'a str>,
    ) -> Result<bool, String> {
        let MeddraVersionOperand::Operation(id) = &self.version else {
            return Ok(false);
        };
        let value = text(id).ok_or_else(|| id.clone())?;
        self.version = MeddraVersionOperand::Literal(value.to_owned());
        Ok(true)
    }

    /// The `$id` of a symbolic version operand, when carried.
    #[allow(dead_code)] // consumed by the typed-rule IR validation
    pub(crate) fn operation_id(&self) -> Option<&str> {
        match &self.version {
            MeddraVersionOperand::Operation(id) => Some(id.as_str()),
            _ => None,
        }
    }

    /// Whether `version` is still a symbolic operation reference — a
    /// direct `Plan::collect` path must reject it.
    pub(crate) fn is_symbolic(&self) -> bool {
        matches!(self.version, MeddraVersionOperand::Operation(_))
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// The version operand's column name when it is per-row.
    pub(crate) fn version_column(&self) -> Option<&str> {
        match &self.version {
            MeddraVersionOperand::Column(name) => Some(name),
            _ => None,
        }
    }

    /// The inferred guard's column name, when attached.
    pub(crate) fn applicability_column(&self) -> Option<&str> {
        self.applicability
            .as_ref()
            .map(|(column, _)| column.as_str())
    }

    /// Maps every column name the leaf references — `name`, the
    /// column version operand, and the guard column.
    pub(crate) fn map_names<E>(
        &mut self,
        mut map: impl FnMut(String) -> Result<String, E>,
    ) -> Result<(), E> {
        self.name = map(std::mem::take(&mut self.name))?;
        if let MeddraVersionOperand::Column(name) = &mut self.version {
            *name = map(std::mem::take(name))?;
        }
        if let Some((column, _)) = &mut self.applicability {
            *column = map(std::mem::take(column))?;
        }
        Ok(())
    }

    /// The three columns the leaf scans accept `Utf8`/`LargeUtf8`
    /// only — like the date leaf's text contract.
    pub(crate) fn accepts(data_type: &DataType) -> bool {
        matches!(data_type, DataType::Utf8 | DataType::LargeUtf8)
    }

    /// Typed per-row outcomes. `version` supplies the operand column's
    /// array only when the operand is a column; `guard` the
    /// applicability column's array only when inferred. A row the
    /// guard excludes — nonmatching or null guard cell — passes
    /// without parsing. An applicable row's null date selects no
    /// release (Fail); a null or empty version cell is
    /// `MissingReference`; a malformed date is `IncompatibleTypes`.
    pub(crate) fn codes(
        &self,
        left: &dyn Array,
        version: Option<&dyn Array>,
        guard: Option<&dyn Array>,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        let cells = StringCells::new(left, &self.name)?;
        let guard_cells = guard
            .map(|array| {
                let (column, _) = self.applicability.as_ref().expect("guard implies guard");
                StringCells::new(array, column)
            })
            .transpose()?;
        let version_cells = version
            .map(|array| {
                let name = self.version_column().expect("version array implies column");
                StringCells::new(array, name)
            })
            .transpose()?;
        (0..cells.len())
            .map(|row| {
                if let Some(cells) = &guard_cells {
                    let expected = &self.applicability.as_ref().expect("checked").1;
                    if cells.cell(row) != Some(expected.as_str()) {
                        return Ok(RowOutcome::Pass);
                    }
                }
                let declared = match &self.version {
                    MeddraVersionOperand::Literal(text) => text.as_str(),
                    MeddraVersionOperand::Column(name) => {
                        match version_cells.as_ref().expect("bound").cell(row) {
                            Some(text) if !text.is_empty() => text,
                            _ => {
                                return Err(EvaluationError::MissingReference {
                                    reason: format!(
                                        "declared version column {name:?} holds an empty cell \
                                         at row {row}"
                                    ),
                                });
                            }
                        }
                    }
                    MeddraVersionOperand::Operation(_) => {
                        return Err(EvaluationError::InvalidDefinition {
                            reason: "a symbolic MedDRA version operand binds only within a rule"
                                .to_string(),
                        });
                    }
                };
                let start: Option<NaiveDate> = match cells.cell(row) {
                    None => None,
                    Some(text) => Some(parse_study_start_date(text)?),
                };
                Ok(meddra_version_outcome(start, declared))
            })
            .collect()
    }
}

enum StringCells<'a> {
    Utf8(&'a StringArray),
    LargeUtf8(&'a LargeStringArray),
}

impl<'a> StringCells<'a> {
    fn new(array: &'a dyn Array, name: &str) -> Result<Self, EvaluationError> {
        match array.data_type() {
            DataType::Utf8 => Ok(Self::Utf8(
                array
                    .as_any()
                    .downcast_ref::<StringArray>()
                    .expect("checked above"),
            )),
            DataType::LargeUtf8 => Ok(Self::LargeUtf8(
                array
                    .as_any()
                    .downcast_ref::<LargeStringArray>()
                    .expect("checked above"),
            )),
            other => Err(EvaluationError::IncompatibleTypes {
                reason: format!("MedDRA version column {name:?} declares unsupported type {other}"),
            }),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Utf8(array) => array.len(),
            Self::LargeUtf8(array) => array.len(),
        }
    }

    fn cell(&self, row: usize) -> Option<&'a str> {
        match self {
            Self::Utf8(array) => (!array.is_null(row)).then(|| array.value(row)),
            Self::LargeUtf8(array) => (!array.is_null(row)).then(|| array.value(row)),
        }
    }
}

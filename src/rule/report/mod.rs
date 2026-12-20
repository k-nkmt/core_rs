use super::*;

pub(crate) mod define_presence;
pub(crate) mod group_findings;
pub(crate) mod matched_relrec_dataset;
pub(crate) mod study;

/// Accounting convention: each owned copy is charged its payload bytes
/// plus this fixed overhead covering the `Arc` header and slice
/// bookkeeping. Vector slots are charged `size_of` their element.
pub(crate) const OWNED_OVERHEAD: usize = 32;

/// Mutually exclusive finding storage: a report carries either
/// per-row `Record` findings, per-variable `Variable Metadata
/// Check` findings, or the single `Dataset` finding.
pub(crate) enum Findings {
    Record(Vec<RecordFinding>),
    Variable(Vec<VariableFinding>),
    Dataset(Option<DatasetFinding>),
    Group(Vec<GroupFinding>),
}

impl From<yaml::Reject> for RuleDiagnostic {
    fn from(reject: yaml::Reject) -> Self {
        Self {
            code: "invalid_definition",
            message: reject.message,
            path: reject.path,
            line: reject.position.map(|p| p.0),
            column: reject.position.map(|p| p.1),
        }
    }
}

impl From<&EvaluationError> for RuleDiagnostic {
    fn from(error: &EvaluationError) -> Self {
        Self {
            code: match error {
                EvaluationError::MissingAttribute { .. } => "missing_attribute",
                EvaluationError::MissingReference { .. } => "missing_reference",
                EvaluationError::UnresolvedReference { .. } => "unresolved_reference",
                _ => "evaluation_error",
            },
            message: error.to_string(),
            path: None,
            line: None,
            column: None,
        }
    }
}

pub(crate) fn status_of(error: &EvaluationError) -> ExecutionStatus {
    match error {
        EvaluationError::UnknownColumn { .. }
        | EvaluationError::UnsupportedType { .. }
        | EvaluationError::IncompatibleTypes { .. }
        | EvaluationError::MissingAttribute { .. }
        | EvaluationError::MissingReference { .. }
        | EvaluationError::UnresolvedReference { .. } => ExecutionStatus::Incomplete,
        _ => ExecutionStatus::Error,
    }
}

/// Maps an engine failure to a diagnostic. A comparison preflight
/// type failure carries the resolved operand names of the one
/// condition that failed; other errors — including presence type
/// failures, whose reason already names the column — surface their
/// own message.
pub(crate) fn engine_diagnostic(failure: &engine::EvaluationFailure) -> RuleDiagnostic {
    let error = failure.error();
    let message = match (error, failure.context()) {
        (EvaluationError::UnsupportedType { data_type }, Some(operands)) => {
            format!("operands {operands} declare unsupported type {data_type}")
        }
        (EvaluationError::IncompatibleTypes { reason }, Some(operands)) => {
            format!("operands {operands}: {reason}")
        }
        (EvaluationError::IncompatibleTypes { reason }, None) => reason.clone(),
        _ => error.to_string(),
    };
    RuleDiagnostic {
        code: if matches!(error, EvaluationError::MissingAttribute { .. }) {
            "missing_attribute"
        } else if matches!(error, EvaluationError::MissingReference { .. }) {
            "missing_reference"
        } else {
            "evaluation_error"
        },
        message,
        path: None,
        line: None,
        column: None,
    }
}

/// Strings shared by every finding the run produces. Built lazily on
/// the first finding so zero-finding evaluations charge nothing.
pub(crate) struct SharedStrings {
    dataset_id: Arc<str>,
    message: Arc<str>,
    names: Vec<Arc<str>>,
    /// The right dataset's ID, shared by every Match finding.
    matched_id: Option<Arc<str>>,
}

impl SharedStrings {
    /// Bytes to reserve before [`SharedStrings::new`] allocates.
    fn bytes(
        dataset_id: &str,
        message: &str,
        names: &[String],
        matched_id: Option<&str>,
    ) -> Result<usize, EvaluationError> {
        let mut bytes = dataset_id.len() + message.len() + 2 * OWNED_OVERHEAD;
        if let Some(matched_id) = matched_id {
            bytes += matched_id.len() + OWNED_OVERHEAD + size_of::<Arc<str>>();
        }
        for name in names {
            bytes = bytes
                .checked_add(name.len() + OWNED_OVERHEAD + size_of::<Arc<str>>())
                .ok_or_else(|| EvaluationError::CapacityExceeded {
                    resource: CapacityResource::ResultSet,
                    needed: usize::MAX,
                    limit: usize::MAX,
                })?;
        }
        Ok(bytes)
    }

    fn new(dataset_id: &str, message: &str, names: &[String], matched_id: Option<&str>) -> Self {
        Self {
            dataset_id: Arc::from(dataset_id),
            message: Arc::from(message),
            names: names.iter().map(|n| Arc::from(n.as_str())).collect(),
            matched_id: matched_id.map(Arc::from),
        }
    }
}

/// Extracts the typed cell of an output column without copying.
pub(crate) fn output_cell<'a>(
    array: &'a dyn Array,
    row: usize,
) -> Result<Option<&'a str>, EvaluationError> {
    if array.is_null(row) {
        return Ok(None);
    }
    match array.data_type() {
        DataType::Utf8 => Ok(Some(
            array
                .as_any()
                .downcast_ref::<StringArray>()
                .ok_or_else(|| EvaluationError::InvalidOutcome {
                    reason: "output column type changed between checks".to_string(),
                })?
                .value(row),
        )),
        DataType::LargeUtf8 => Ok(Some(
            array
                .as_any()
                .downcast_ref::<LargeStringArray>()
                .ok_or_else(|| EvaluationError::InvalidOutcome {
                    reason: "output column type changed between checks".to_string(),
                })?
                .value(row),
        )),
        _ => Ok(None),
    }
}

/// Declared types `Record` outputs may carry: the full Arrow integer
/// and float family — read as `Int64`, `UInt64`, or `Float64` cells.
pub(crate) fn is_record_numeric_output(data_type: &DataType) -> bool {
    match data_type {
        DataType::Int8
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::UInt8
        | DataType::UInt16
        | DataType::UInt32
        | DataType::UInt64
        | DataType::Float32
        | DataType::Float64 => true,
        DataType::Decimal128(_, _) => supported_decimal128(data_type),
        _ => false,
    }
}

/// Downcasts `array` to `PrimitiveArray<T>` and reads `row` — the
/// same "type changed between checks" guard as the text readers.
pub(crate) fn numeric_cell<T: ArrowPrimitiveType>(
    array: &dyn Array,
    row: usize,
) -> Result<T::Native, EvaluationError> {
    array
        .as_any()
        .downcast_ref::<PrimitiveArray<T>>()
        .ok_or_else(|| EvaluationError::InvalidOutcome {
            reason: "output column type changed between checks".to_string(),
        })
        .map(|typed| typed.value(row))
}

/// Reads one output cell into a typed value. `Utf8`/`LargeUtf8`, the
/// Arrow numeric family, and — on the Define-XML metadata
/// projection — `Boolean` reach this point; other types were
/// rejected during output-column resolution.
pub(crate) fn output_value(array: &dyn Array, row: usize) -> Result<OutputValue, EvaluationError> {
    if array.is_null(row) {
        return Ok(OutputValue::Null);
    }
    match array.data_type() {
        DataType::Utf8 | DataType::LargeUtf8 => Ok(OutputValue::Text(
            output_cell(array, row)?.unwrap_or_default().to_string(),
        )),
        DataType::Int8 => Ok(OutputValue::Int64(i64::from(numeric_cell::<Int8Type>(
            array, row,
        )?))),
        DataType::Int16 => Ok(OutputValue::Int64(i64::from(numeric_cell::<Int16Type>(
            array, row,
        )?))),
        DataType::Int32 => Ok(OutputValue::Int64(i64::from(numeric_cell::<Int32Type>(
            array, row,
        )?))),
        DataType::Int64 => Ok(OutputValue::Int64(numeric_cell::<Int64Type>(array, row)?)),
        DataType::UInt8 => Ok(OutputValue::UInt64(u64::from(numeric_cell::<UInt8Type>(
            array, row,
        )?))),
        DataType::UInt16 => Ok(OutputValue::UInt64(u64::from(numeric_cell::<UInt16Type>(
            array, row,
        )?))),
        DataType::UInt32 => Ok(OutputValue::UInt64(u64::from(numeric_cell::<UInt32Type>(
            array, row,
        )?))),
        DataType::UInt64 => Ok(OutputValue::UInt64(numeric_cell::<UInt64Type>(array, row)?)),
        DataType::Float32 => Ok(OutputValue::Float64(f64::from(
            numeric_cell::<Float32Type>(array, row)?,
        ))),
        DataType::Float64 => Ok(OutputValue::Float64(numeric_cell::<Float64Type>(
            array, row,
        )?)),
        DataType::Decimal128(_, scale) if supported_decimal128(array.data_type()) => {
            let typed = array
                .as_any()
                .downcast_ref::<Decimal128Array>()
                .ok_or_else(|| EvaluationError::InvalidOutcome {
                    reason: "output column type changed between checks".to_string(),
                })?;
            Ok(OutputValue::Decimal128(typed.value(row), *scale))
        }
        DataType::Boolean => Ok(OutputValue::Boolean(
            array
                .as_any()
                .downcast_ref::<BooleanArray>()
                .ok_or_else(|| EvaluationError::InvalidOutcome {
                    reason: "output column type changed between checks".to_string(),
                })?
                .value(row),
        )),
        other => Err(EvaluationError::UnsupportedType {
            data_type: other.clone(),
        }),
    }
}

/// A `List<Utf8>` cell's members as a shared string list output —
/// the Define Item projection's `define_variable_codelist_coded_codes`.
/// An outer null reports `Null`; members copy in cell order with
/// duplicates kept, reserving their own result permit.
pub(crate) fn output_string_list(
    array: &dyn Array,
    row: usize,
    budget: &Budget,
) -> Result<OutputValue, EvaluationError> {
    if array.is_null(row) {
        return Ok(OutputValue::Null);
    }
    let list = array.as_any().downcast_ref::<ListArray>().ok_or_else(|| {
        EvaluationError::InvalidOutcome {
            reason: "output column type changed between checks".to_string(),
        }
    })?;
    let values = list
        .values()
        .as_any()
        .downcast_ref::<StringArray>()
        .ok_or_else(|| EvaluationError::InvalidOutcome {
            reason: "output column type changed between checks".to_string(),
        })?;
    let offsets = list.value_offsets();
    let range = offsets[row] as usize..offsets[row + 1] as usize;
    // The projection writes only non-null member text.
    let copied = StringList::copy(range.map(|index| values.value(index)), budget)?;
    Ok(OutputValue::StringList(copied.into_shared()?))
}

/// Byte length of a text cell for reservation; null and non-text
/// cells contribute no payload.
pub(crate) fn output_len(array: &dyn Array, row: usize) -> usize {
    output_cell(array, row).ok().flatten().map_or(0, str::len)
}

/// Grows `items` to its next geometric capacity, charging the
/// capacity delta to `permit` before the allocation happens. Vec
/// element-count bounds keep the charged bytes under `isize::MAX`.
pub(crate) fn grow_vec<T>(
    items: &mut Vec<T>,
    permit: &mut ResultPermit,
) -> Result<(), EvaluationError> {
    if items.len() < items.capacity() {
        return Ok(());
    }
    let new_cap = items.capacity().saturating_mul(2).max(4);
    let additional = (new_cap - items.capacity())
        .checked_mul(size_of::<T>())
        .filter(|bytes| *bytes <= isize::MAX as usize)
        .ok_or_else(|| EvaluationError::CapacityExceeded {
            resource: CapacityResource::ResultSet,
            needed: usize::MAX,
            limit: isize::MAX as usize,
        })?;
    permit.grow(additional)?;
    items
        .try_reserve_exact(new_cap - items.capacity())
        .map_err(|_| EvaluationError::Backend {
            reason: "result buffer allocation failed".to_string(),
        })?;
    Ok(())
}

/// Copies one ungrouped numeric distinct result into a finding output.
pub(crate) fn numeric_distinct_output(
    members: &operations::NumericDistinctValues,
) -> crate::OutputValue {
    match members.values() {
        operations::NumericDistinctMembers::Int64(values) => {
            crate::OutputValue::Int64List(values.clone())
        }
        operations::NumericDistinctMembers::Float32(values) => {
            crate::OutputValue::Float64List(values.iter().map(|value| f64::from(*value)).collect())
        }
        operations::NumericDistinctMembers::Float64(values) => {
            crate::OutputValue::Float64List(values.clone())
        }
        operations::NumericDistinctMembers::Decimal128(values, scale) => {
            crate::OutputValue::Decimal128List(
                values.iter().map(|value| (*value, *scale)).collect(),
            )
        }
    }
}

/// The numeric payload bytes an ungrouped numeric distinct output copies.
pub(crate) fn numeric_distinct_payload_bytes(members: &operations::NumericDistinctValues) -> usize {
    match members.values() {
        operations::NumericDistinctMembers::Int64(values) => values.len() * size_of::<i64>(),
        operations::NumericDistinctMembers::Float32(values) => values.len() * size_of::<f64>(),
        operations::NumericDistinctMembers::Float64(values) => values.len() * size_of::<f64>(),
        operations::NumericDistinctMembers::Decimal128(values, _) => {
            values.len() * size_of::<(i128, i8)>()
        }
    }
}

/// Clones one scalar output cell into a finding. `OutputValue` is
/// deliberately not `Clone` — owned payloads duplicate without a
/// reservation — so the copy is explicit here and the caller charges
/// the payload bytes before cloning. Lists share their `Arc` — a
/// shared `StringList` carries its own reservation.
pub(crate) fn clone_scalar_output(value: &crate::OutputValue) -> crate::OutputValue {
    match value {
        crate::OutputValue::Text(text) => crate::OutputValue::Text(text.clone()),
        crate::OutputValue::Int64(value) => crate::OutputValue::Int64(*value),
        crate::OutputValue::UInt64(value) => crate::OutputValue::UInt64(*value),
        crate::OutputValue::Float64(value) => crate::OutputValue::Float64(*value),
        crate::OutputValue::Decimal128(coefficient, scale) => {
            crate::OutputValue::Decimal128(*coefficient, *scale)
        }
        crate::OutputValue::Boolean(value) => crate::OutputValue::Boolean(*value),
        crate::OutputValue::Null => crate::OutputValue::Null,
        crate::OutputValue::StringList(list) => {
            crate::OutputValue::StringList(std::sync::Arc::clone(list))
        }
        crate::OutputValue::Int64List(values) => crate::OutputValue::Int64List(values.clone()),
        crate::OutputValue::Float64List(values) => crate::OutputValue::Float64List(values.clone()),
        crate::OutputValue::Decimal128List(values) => {
            crate::OutputValue::Decimal128List(values.clone())
        }
    }
}

/// The owned payload bytes one scalar output cell carries — the text
/// length for a text value, the list payload for a list clone (zero:
/// a shared list carries its own reservation), nothing for numeric
/// and null cells.
pub(crate) fn scalar_payload_bytes(value: &crate::OutputValue) -> usize {
    match value {
        crate::OutputValue::Text(text) => text.len(),
        crate::OutputValue::Int64List(values) => values.len() * size_of::<i64>(),
        crate::OutputValue::Float64List(values) => values.len() * size_of::<f64>(),
        crate::OutputValue::Decimal128List(values) => values.len() * size_of::<(i128, i8)>(),
        _ => 0,
    }
}

/// Collects findings from typed span outcomes. One [`ResultPermit`]
/// covers every report-owned byte: shared strings, finding vector
/// capacity deltas, and per-finding payloads — each grown before the
/// matching allocation.
pub(crate) struct FindingCollector<'a> {
    dataset_id: &'a str,
    message: &'a str,
    output_names: &'a [String],
    pub(crate) outputs: Vec<ResolvedOutput<'a>>,
    /// The right dataset's ID for Match findings.
    matched_id: Option<&'a str>,
    shared: Option<SharedStrings>,
    pub(crate) findings: Vec<RecordFinding>,
    pub(crate) saw_rows: bool,
    pub(crate) saw_skip: bool,
    /// The evaluation budget a `ColumnStringList` output reserves
    /// its per-finding list copies against.
    budget: &'a Budget,
    /// Declared last so the data the reservation covers drops first.
    pub(crate) permit: ResultPermit,
}

impl<'a> FindingCollector<'a> {
    pub(crate) fn new(
        dataset_id: &'a str,
        message: &'a str,
        output_names: &'a [String],
        outputs: Vec<ResolvedOutput<'a>>,
        matched_id: Option<&'a str>,
        budget: &'a Budget,
    ) -> Result<Self, EvaluationError> {
        Ok(Self {
            dataset_id,
            message,
            output_names,
            outputs,
            matched_id,
            budget,
            shared: None,
            findings: Vec::new(),
            saw_rows: false,
            saw_skip: false,
            permit: budget.reserve_result_owned(0)?,
        })
    }

    /// Builds the shared finding strings on first use, covering them
    /// and the retained permit's own storage in the reservation.
    fn ensure_shared(&mut self) -> Result<(), EvaluationError> {
        if self.shared.is_none() {
            let bytes = SharedStrings::bytes(
                self.dataset_id,
                self.message,
                self.output_names,
                self.matched_id,
            )?
            .checked_add(size_of::<ResultPermit>())
            .ok_or_else(|| EvaluationError::CapacityExceeded {
                resource: CapacityResource::ResultSet,
                needed: usize::MAX,
                limit: usize::MAX,
            })?;
            self.permit.grow(bytes)?;
            self.shared = Some(SharedStrings::new(
                self.dataset_id,
                self.message,
                self.output_names,
                self.matched_id,
            ));
        }
        Ok(())
    }

    pub(crate) fn on_span(
        &mut self,
        context: &SpanContext<'_>,
        tags: &mut dyn Iterator<Item = Result<RowOutcome, EvaluationError>>,
    ) -> Result<(), EvaluationError> {
        self.on_span_inner(context, tags, None, None)
    }

    /// A cell-check span: findings carry `variable_name` — the one
    /// scanned column's raw name — shared by `Arc` across the span
    /// and reserved only when the first failing cell allocates it.
    pub(crate) fn on_cell_span(
        &mut self,
        context: &SpanContext<'_>,
        tags: &mut dyn Iterator<Item = Result<RowOutcome, EvaluationError>>,
        variable_name: &str,
    ) -> Result<(), EvaluationError> {
        self.on_span_inner(context, tags, None, Some(variable_name))
    }

    /// A span of joined rows: `rows[i]` gives the left and optional
    /// right origins of joined row `i`.
    pub(crate) fn on_matched_span(
        &mut self,
        context: &SpanContext<'_>,
        tags: &mut dyn Iterator<Item = Result<RowOutcome, EvaluationError>>,
        rows: &[MatchedRow],
    ) -> Result<(), EvaluationError> {
        self.on_span_inner(context, tags, Some(rows), None)
    }

    fn on_span_inner(
        &mut self,
        context: &SpanContext<'_>,
        tags: &mut dyn Iterator<Item = Result<RowOutcome, EvaluationError>>,
        matched_rows: Option<&[MatchedRow]>,
        cell_name: Option<&str>,
    ) -> Result<(), EvaluationError> {
        // Spans exist only for non-empty batches.
        self.saw_rows = true;
        // The shared variable name allocates on the first failing
        // cell — pass-only scans reserve nothing.
        let mut shared_variable: Option<Arc<str>> = None;
        for (row, tag) in tags.enumerate() {
            match tag? {
                RowOutcome::Fail => {
                    if cell_name.is_some() && shared_variable.is_none() {
                        let bytes = cell_name
                            .expect("checked above")
                            .len()
                            .checked_add(OWNED_OVERHEAD)
                            .ok_or_else(|| EvaluationError::CapacityExceeded {
                                resource: CapacityResource::ResultSet,
                                needed: usize::MAX,
                                limit: usize::MAX,
                            })?;
                        self.permit.grow(bytes)?;
                        shared_variable = cell_name.map(Arc::from);
                    }
                    // A cell finding's `variable_value` keeps the raw
                    // field's dtype — outside the adopted four the
                    // value is undecidable, reported only once a
                    // failing cell actually outputs it. `Boolean` is
                    // adopted only by the Define-XML metadata
                    // projection, not here.
                    if cell_name.is_some() {
                        for output in &self.outputs {
                            let ResolvedOutput::Column(index) = *output else {
                                continue;
                            };
                            if context.batch.schema().field(index).name() != "variable_value" {
                                continue;
                            }
                            let data_type = context.batch.column(index).data_type();
                            let adopted = matches!(
                                data_type,
                                DataType::Utf8
                                    | DataType::LargeUtf8
                                    | DataType::Int64
                                    | DataType::Float32
                                    | DataType::Float64
                            ) || supported_decimal128(data_type);
                            if !adopted {
                                return Err(EvaluationError::UnsupportedType {
                                    data_type: data_type.clone(),
                                });
                            }
                        }
                    }
                    self.push_finding(context, row, matched_rows, shared_variable.as_ref())?;
                }
                RowOutcome::Skip => self.saw_skip = true,
                RowOutcome::Pass => {}
            }
        }
        Ok(())
    }

    fn push_finding(
        &mut self,
        context: &SpanContext<'_>,
        row: usize,
        matched_rows: Option<&[MatchedRow]>,
        variable: Option<&Arc<str>>,
    ) -> Result<(), EvaluationError> {
        self.ensure_shared()?;
        grow_vec(&mut self.findings, &mut self.permit)?;
        // Size the owned payload copies first so the reservation lands
        // before any allocation: a list output shares one `Arc` with
        // every finding, so only its slot is charged.
        let mut bytes = self
            .outputs
            .len()
            .checked_mul(size_of::<NamedOutputValue>())
            .ok_or_else(|| EvaluationError::CapacityExceeded {
                resource: CapacityResource::ResultSet,
                needed: usize::MAX,
                limit: usize::MAX,
            })?;
        for output in &self.outputs {
            let payload = match *output {
                ResolvedOutput::Column(index) => {
                    output_len(context.batch.column(index).as_ref(), row) + OWNED_OVERHEAD
                }
                ResolvedOutput::Text(text) => text.map_or(0, |text| text.len() + OWNED_OVERHEAD),
                ResolvedOutput::Scalar { value, .. } => {
                    scalar_payload_bytes(value) + OWNED_OVERHEAD
                }
                // The list cell copies through `output_string_list`,
                // which reserves its own permit — only the value
                // slot counts here.
                ResolvedOutput::ColumnStringList(_)
                | ResolvedOutput::StringList(_)
                | ResolvedOutput::RowStringList(..)
                | ResolvedOutput::GroupedStringList(..)
                | ResolvedOutput::GroupedNumericList { .. }
                | ResolvedOutput::NumericList { .. } => 0,
                ResolvedOutput::Define(attribute) => match attribute {
                    crate::operations::DefineAttribute::Text(text) => text.len() + OWNED_OVERHEAD,
                    _ => 0,
                },
            };
            bytes =
                bytes
                    .checked_add(payload)
                    .ok_or_else(|| EvaluationError::CapacityExceeded {
                        resource: CapacityResource::ResultSet,
                        needed: usize::MAX,
                        limit: usize::MAX,
                    })?;
        }
        self.permit.grow(bytes)?;

        let shared = self.shared.as_ref().expect("shared strings initialized");
        let mut values = Vec::with_capacity(self.outputs.len());
        for (position, output) in self.outputs.iter().enumerate() {
            let value = match *output {
                ResolvedOutput::Column(index) => {
                    output_value(context.batch.column(index).as_ref(), row)?
                }
                ResolvedOutput::ColumnStringList(index) => {
                    output_string_list(context.batch.column(index).as_ref(), row, self.budget)?
                }
                ResolvedOutput::StringList(list) => OutputValue::StringList(Arc::clone(list)),
                ResolvedOutput::NumericList { members, .. } => {
                    self.permit.grow(numeric_distinct_payload_bytes(members))?;
                    numeric_distinct_output(members)
                }
                ResolvedOutput::Scalar { value, .. } => clone_scalar_output(value),
                ResolvedOutput::RowStringList(index, row_lists) => {
                    let key = output_cell(context.batch.column(index).as_ref(), row)?;
                    let list = row_lists.get(key);
                    OutputValue::StringList(
                        StringList::copy(list.iter().map(String::as_str), self.budget)?
                            .into_shared()?,
                    )
                }
                ResolvedOutput::GroupedStringList(ref keys, values) => {
                    keys.with_row_key(context.batch, row, self.budget, |key| {
                        let list = values.get(key).map_or(&[][..], Vec::as_slice);
                        Ok(OutputValue::StringList(
                            StringList::copy(list.iter().copied(), self.budget)?.into_shared()?,
                        ))
                    })?
                }
                ResolvedOutput::GroupedNumericList {
                    ref keys,
                    groups,
                    element_type,
                } => keys.with_row_key(context.batch, row, self.budget, |key| {
                    let members = if matched_rows.is_some_and(|pairs| pairs[row].right.is_none())
                        || key.contains(&operations::GroupKeyPart::Null)
                    {
                        None
                    } else {
                        groups.get(key)
                    };
                    let len = members.map_or(0, HashMap::len);
                    let width = match element_type {
                        DataType::Int64 | DataType::Float32 | DataType::Float64 => size_of::<i64>(),
                        DataType::Decimal128(_, _) => size_of::<(i128, i8)>(),
                        _ => unreachable!(
                            "a grouped numeric distinct result carries its numeric source type"
                        ),
                    };
                    let bytes =
                        len.checked_mul(width)
                            .ok_or(EvaluationError::CapacityExceeded {
                                resource: CapacityResource::ResultSet,
                                needed: usize::MAX,
                                limit: usize::MAX,
                            })?;
                    self.permit.grow(bytes)?;
                    match element_type {
                        DataType::Int64 => {
                            let mut values = vec![0; len];
                            for (member, &index) in members.into_iter().flatten() {
                                values[index] = member.as_i64();
                            }
                            Ok(OutputValue::Int64List(values))
                        }
                        DataType::Float32 => {
                            let mut values = vec![0.0; len];
                            for (member, &index) in members.into_iter().flatten() {
                                values[index] = f64::from(member.as_f32());
                            }
                            Ok(OutputValue::Float64List(values))
                        }
                        DataType::Float64 => {
                            let mut values = vec![0.0; len];
                            for (member, &index) in members.into_iter().flatten() {
                                values[index] = member.as_f64();
                            }
                            Ok(OutputValue::Float64List(values))
                        }
                        DataType::Decimal128(_, scale) => {
                            let mut values = vec![(0i128, *scale); len];
                            for (member, &index) in members.into_iter().flatten() {
                                values[index] = member.as_decimal(*scale)?;
                            }
                            Ok(OutputValue::Decimal128List(values))
                        }
                        _ => unreachable!(
                            "a grouped numeric distinct result carries its numeric source type"
                        ),
                    }
                })?,
                ResolvedOutput::Text(text) => text.map_or(OutputValue::Null, |text| {
                    OutputValue::Text(text.to_string())
                }),
                ResolvedOutput::Define(attribute) => attribute.into_output(),
            };
            values.push(NamedOutputValue {
                name: shared.names[position].clone(),
                value,
            });
        }
        let (origin, matched) = match matched_rows {
            Some(rows) => {
                let pair = rows[row];
                (
                    pair.left,
                    pair.right.map(|right| {
                        (
                            shared
                                .matched_id
                                .as_ref()
                                .expect("a matched finding carries the right ID")
                                .clone(),
                            right,
                        )
                    }),
                )
            }
            None => (
                RowOrigin {
                    batch_ordinal: context.batch_ordinal,
                    row_in_batch: row,
                    global_row: context.global_base + row,
                },
                None,
            ),
        };
        self.findings.push(RecordFinding {
            dataset_id: shared.dataset_id.clone(),
            message: shared.message.clone(),
            origin,
            matched,
            variable_name: variable.cloned(),
            values,
        });
        Ok(())
    }
}

/// Collects failing-row origins from typed span outcomes for a
/// `Dataset`-sensitivity rule. Only the origin vector is retained
/// during the scan; shared strings and output values are projected —
/// and reserved — only once a failure makes the finding certain.
pub(crate) struct DatasetCollector {
    pub(crate) failing_rows: Vec<RowOrigin>,
    pub(crate) saw_rows: bool,
    pub(crate) saw_skip: bool,
    /// Declared last so the data the reservation covers drops first.
    pub(crate) permit: ResultPermit,
}

impl DatasetCollector {
    pub(crate) fn new(budget: &Budget) -> Result<Self, EvaluationError> {
        Ok(Self {
            failing_rows: Vec::new(),
            saw_rows: false,
            saw_skip: false,
            permit: budget.reserve_result_owned(0)?,
        })
    }

    pub(crate) fn on_span(
        &mut self,
        context: &SpanContext<'_>,
        tags: &mut dyn Iterator<Item = Result<RowOutcome, EvaluationError>>,
    ) -> Result<(), EvaluationError> {
        self.saw_rows = true;
        for (row, tag) in tags.enumerate() {
            match tag? {
                RowOutcome::Fail => {
                    grow_vec(&mut self.failing_rows, &mut self.permit)?;
                    self.failing_rows.push(RowOrigin {
                        batch_ordinal: context.batch_ordinal,
                        row_in_batch: row,
                        global_row: context.global_base + row,
                    });
                }
                RowOutcome::Skip => self.saw_skip = true,
                RowOutcome::Pass => {}
            }
        }
        Ok(())
    }
}

/// Collects the failing joined pairs of a `Sensitivity: Dataset`
/// `Match Datasets` scan. Only the pair vector is retained during
/// the scan; the finding's outputs project from the original tables
/// once a failure is certain.
pub(crate) struct MatchedDatasetCollector {
    pub(crate) pairs: Vec<MatchedDatasetRow>,
    pub(crate) saw_rows: bool,
    pub(crate) saw_skip: bool,
    /// Declared last so the data the reservation covers drops first.
    pub(crate) permit: ResultPermit,
}

impl MatchedDatasetCollector {
    pub(crate) fn new(budget: &Budget) -> Result<Self, EvaluationError> {
        Ok(Self {
            pairs: Vec::new(),
            saw_rows: false,
            saw_skip: false,
            permit: budget.reserve_result_owned(0)?,
        })
    }

    pub(crate) fn on_matched_span(
        &mut self,
        _context: &SpanContext<'_>,
        tags: &mut dyn Iterator<Item = Result<RowOutcome, EvaluationError>>,
        rows: &[MatchedRow],
    ) -> Result<(), EvaluationError> {
        self.saw_rows = true;
        for (row, tag) in tags.enumerate() {
            match tag? {
                RowOutcome::Fail => {
                    grow_vec(&mut self.pairs, &mut self.permit)?;
                    self.pairs.push(MatchedDatasetRow {
                        left: rows[row].left,
                        right: rows[row].right,
                        right_dataset_id: None,
                    });
                }
                RowOutcome::Skip => self.saw_skip = true,
                RowOutcome::Pass => {}
            }
        }
        Ok(())
    }
}

/// Failure kinds the deferred Dataset projection can hit. `Incomplete`
/// covers unresolvable output columns and cells; `Error` covers
/// capacity and internal failures. Partial work is discarded by
/// dropping the collector — the reservation is released with it.
pub(crate) type ProjectionResult<T> = Result<T, (ExecutionStatus, RuleDiagnostic)>;

pub(crate) fn projection_error(error: &EvaluationError) -> (ExecutionStatus, RuleDiagnostic) {
    (status_of(error), error.into())
}

/// Escapes one output cell text for the joined value: `\` becomes
/// `\\` and `,` becomes `\,` so the `, ` separator stays unambiguous.
/// Counts UTF-8 bytes — both escapees are ASCII, so each adds exactly
/// one prefix byte over the text's own length.
pub(crate) fn escaped_len(text: &str) -> usize {
    text.len()
        + text
            .bytes()
            .filter(|byte| matches!(byte, b'\\' | b','))
            .count()
}

pub(crate) fn escape_into(text: &str, out: &mut String) {
    for c in text.chars() {
        if c == '\\' || c == ',' {
            out.push('\\');
        }
        out.push(c);
    }
}

/// One `(text, origin, first-seen sequence)` triple collected during the
/// projection pass over caller batches. Text cells borrow the input;
/// numeric cells own their decimal rendering.
pub(crate) type ProjectedCell<'a> = (Cow<'a, str>, RowOrigin, usize);

/// One readable Dataset output cell.
pub(crate) enum DatasetCell<'a> {
    /// Arrow null, or a numeric `NaN`: neither contributes text.
    Missing,
    /// The displayable finite text.
    Value(Cow<'a, str>),
    /// A positive or negative infinity: the projection is invalid.
    NonFinite,
}

/// Reads one Dataset output cell as display text. Text borrows the
/// input array. Numeric cells format through Rust's positional
/// shortest decimal display; signed zero normalizes to `0`, `NaN`
/// counts as missing, and infinity is reported by the caller as an
/// invalid output.
pub(crate) fn dataset_output_cell<'a>(
    array: &'a dyn Array,
    row: usize,
) -> Result<DatasetCell<'a>, EvaluationError> {
    if array.is_null(row) {
        return Ok(DatasetCell::Missing);
    }
    match array.data_type() {
        DataType::Utf8 | DataType::LargeUtf8 => Ok(output_cell(array, row)?
            .map_or(DatasetCell::Missing, |text| {
                DatasetCell::Value(Cow::Borrowed(text))
            })),
        DataType::Int8 => Ok(DatasetCell::Value(Cow::Owned(
            numeric_cell::<Int8Type>(array, row)?.to_string(),
        ))),
        DataType::Int16 => Ok(DatasetCell::Value(Cow::Owned(
            numeric_cell::<Int16Type>(array, row)?.to_string(),
        ))),
        DataType::Int32 => Ok(DatasetCell::Value(Cow::Owned(
            numeric_cell::<Int32Type>(array, row)?.to_string(),
        ))),
        DataType::Int64 => Ok(DatasetCell::Value(Cow::Owned(
            numeric_cell::<Int64Type>(array, row)?.to_string(),
        ))),
        DataType::UInt8 => Ok(DatasetCell::Value(Cow::Owned(
            numeric_cell::<UInt8Type>(array, row)?.to_string(),
        ))),
        DataType::UInt16 => Ok(DatasetCell::Value(Cow::Owned(
            numeric_cell::<UInt16Type>(array, row)?.to_string(),
        ))),
        DataType::UInt32 => Ok(DatasetCell::Value(Cow::Owned(
            numeric_cell::<UInt32Type>(array, row)?.to_string(),
        ))),
        DataType::UInt64 => Ok(DatasetCell::Value(Cow::Owned(
            numeric_cell::<UInt64Type>(array, row)?.to_string(),
        ))),
        DataType::Float32 => {
            let value = numeric_cell::<Float32Type>(array, row)?;
            Ok(if value.is_nan() {
                DatasetCell::Missing
            } else if !value.is_finite() {
                DatasetCell::NonFinite
            } else if value == 0.0 {
                DatasetCell::Value(Cow::Owned("0".to_string()))
            } else {
                DatasetCell::Value(Cow::Owned(value.to_string()))
            })
        }
        DataType::Decimal128(_, scale) if supported_decimal128(array.data_type()) => {
            let typed = array
                .as_any()
                .downcast_ref::<Decimal128Array>()
                .ok_or_else(|| EvaluationError::InvalidOutcome {
                    reason: "output column type changed between checks".to_string(),
                })?;
            let mut text = String::new();
            format_decimal128(typed.value(row), *scale, &mut text);
            Ok(DatasetCell::Value(Cow::Owned(text)))
        }
        DataType::Boolean => {
            let value = array
                .as_any()
                .downcast_ref::<BooleanArray>()
                .ok_or_else(|| EvaluationError::InvalidOutcome {
                    reason: "output column type changed between checks".to_string(),
                })?
                .value(row);
            Ok(DatasetCell::Value(Cow::Borrowed(if value {
                "true"
            } else {
                "false"
            })))
        }
        DataType::Float64 => {
            let value = numeric_cell::<Float64Type>(array, row)?;
            Ok(if value.is_nan() {
                DatasetCell::Missing
            } else if !value.is_finite() {
                DatasetCell::NonFinite
            } else if value == 0.0 {
                DatasetCell::Value(Cow::Owned("0".to_string()))
            } else {
                DatasetCell::Value(Cow::Owned(value.to_string()))
            })
        }
        _ => Ok(DatasetCell::Missing),
    }
}

/// One resolved output slot: a column index into the evaluated
/// table, or a shared `minus` result an `Output Variables` `$id`
/// names. The list borrows the evaluation's result map so findings
/// can clone the `Arc` without copying.
#[derive(Clone)]
pub(crate) enum ResolvedOutput<'a> {
    Column(usize),
    /// A `List<Utf8>` projection column — the Define Item
    /// projection's codelist-code list — whose cell copies to a
    /// shared `StringList` output per finding.
    ColumnStringList(usize),
    StringList(&'a Arc<StringList>),
    /// A whole-table numeric distinct `$id`, copied into each finding
    /// in the operation result's typed numeric order, with the single
    /// dataset its inputs read when one exists.
    NumericList {
        members: &'a operations::NumericDistinctValues,
        source_dataset_id: Option<&'a str>,
    },
    /// A scalar `extract_metadata` `dataset_name` or `domain_label`
    /// result, borrowed from the rule's text scalars — `None` keeps
    /// an absent Library label as `Null` rather than `""`.
    Text(Option<&'a str>),
    /// A typed scalar operation result, borrowed from the evaluated
    /// operation map, with the single dataset its inputs read when
    /// one exists.
    Scalar {
        value: &'a OutputValue,
        source_dataset_id: Option<&'a str>,
    },
    /// A Define-XML attribute of a declared
    /// `define_variable_metadata` operation, borrowed from the
    /// parsed reference — a cell check's typed scalar output.
    Define(crate::operations::DefineAttribute<'a>),
    /// A row-keyed list `$id` — the row's key column cell selects the
    /// per-key list the finding copies.
    RowStringList(usize, &'a operations::RowLists),
    /// A grouped distinct text `$id` — the row's composite key selects
    /// the member list copied only when that row contributes a finding.
    GroupedStringList(
        Arc<operations::GroupColumns>,
        &'a operations::GroupedValues<'a, Vec<&'a str>>,
    ),
    /// A grouped numeric distinct `$id` — the row's composite key
    /// selects exact members reconstructed in source first-occurrence
    /// order only when that row contributes a finding.
    GroupedNumericList {
        keys: Arc<operations::GroupColumns>,
        groups: &'a operations::GroupedValues<'a, HashMap<operations::NumericKey, usize>>,
        element_type: &'a DataType,
    },
}

/// Resolves each `Output Variables` entry: a declared list `$id`
/// binds its shared list, otherwise `expand_name` expansion, column
/// lookup and uniqueness, then the sensitivity's accepted declared
/// types — stopping at the first failure so that entry decides the
/// diagnostic. Row outputs accept the Arrow numeric family in addition
/// to text. Typed operation outputs are appended by the typed pipeline
/// rather than resolved here.
pub(crate) fn resolve_output_columns<'a>(
    output_names: &[String],
    domain: Option<&str>,
    metadata: &engine::TableMetadata,
    sensitivity: Sensitivity,
    lists: Option<&'a HashMap<String, Arc<StringList>>>,
) -> Result<(Vec<String>, Vec<ResolvedOutput<'a>>), RuleDiagnostic> {
    resolve_output_columns_with_absent(output_names, domain, metadata, sensitivity, lists, &[])
}

/// [`resolve_output_columns`], except an expanded name in
/// `absent_columns` resolves to the shared absent-column text sentinel
/// instead of `invalid_output`. The caller may use this only when the
/// absent name is an indeterminate check input that cannot materialize
/// a finding through the missing conjunct; output-only missing columns
/// remain ordinary resolution failures.
pub(crate) fn resolve_output_columns_with_absent<'a>(
    output_names: &[String],
    domain: Option<&str>,
    metadata: &engine::TableMetadata,
    sensitivity: Sensitivity,
    lists: Option<&'a HashMap<String, Arc<StringList>>>,
    absent_columns: &[String],
) -> Result<(Vec<String>, Vec<ResolvedOutput<'a>>), RuleDiagnostic> {
    let mut resolved_names = Vec::with_capacity(output_names.len());
    let mut outputs = Vec::with_capacity(output_names.len());
    let mut seen = HashSet::with_capacity(output_names.len());
    let mut seen_absent = HashSet::new();
    for name in output_names {
        // A declared list `$id` binds its shared list before any
        // column lookup — `$` names never resolve as columns.
        if let Some(list) = lists.and_then(|lists| lists.get(name)) {
            resolved_names.push(name.clone());
            outputs.push(ResolvedOutput::StringList(list));
            continue;
        }
        let resolved = crate::core::name::expand_name(name.clone(), domain).map_err(|name| {
            output_diagnostic(format!(
                "output variable {name:?} uses the `--` domain prefix but the \
                 dataset carries no domain attribute"
            ))
        })?;
        let Some(&index) = metadata.name_to_index.get(&resolved) else {
            if absent_columns.iter().any(|column| column == &resolved) {
                if !seen_absent.insert(resolved.clone()) {
                    return Err(output_diagnostic(format!(
                        "output variable {name:?} resolves to duplicate column {resolved:?}"
                    )));
                }
                resolved_names.push(resolved);
                outputs.push(ResolvedOutput::Text(Some(
                    crate::rule::term_columns::ABSENT_COLUMN_TEXT,
                )));
                continue;
            }
            return Err(output_diagnostic(format!(
                "output variable {resolved:?} is not present in the dataset"
            )));
        };
        if !seen.insert(index) {
            return Err(output_diagnostic(format!(
                "output variable {name:?} resolves to duplicate column {resolved:?}"
            )));
        }
        let data_type = &metadata.field_types[index];
        let operation_row_list = name.starts_with('$')
            && matches!(
                data_type,
                DataType::List(field) if field.data_type() == &DataType::Utf8
            );
        let operation_row_boolean = name.starts_with('$') && data_type == &DataType::Boolean;
        let accepted = matches!(data_type, DataType::Utf8 | DataType::LargeUtf8)
            || operation_row_list
            || operation_row_boolean
            || (matches!(
                sensitivity,
                Sensitivity::Record | Sensitivity::Dataset | Sensitivity::Group
            ) && is_record_numeric_output(data_type));
        if !accepted {
            return Err(output_diagnostic(format!(
                "output variable {resolved:?} has unsupported type {data_type:?}"
            )));
        }
        resolved_names.push(resolved);
        outputs.push(ResolvedOutput::Column(index));
    }
    Ok((resolved_names, outputs))
}

/// The shared `Outcome.Output Variables` diagnostic shape.
pub(crate) fn output_diagnostic(message: String) -> RuleDiagnostic {
    RuleDiagnostic {
        code: "invalid_output",
        message,
        path: Some("Outcome.Output Variables".to_string()),
        line: None,
        column: None,
    }
}

/// The result/working reservation dimension shared by Dataset output
/// projection. The implementation is identical either way; only the
/// owning pool differs.
trait OutputReservation {
    fn grow_output(&mut self, additional: usize) -> Result<(), EvaluationError>;
    fn output_resource(&self) -> CapacityResource;
}

impl OutputReservation for ResultPermit {
    fn grow_output(&mut self, additional: usize) -> Result<(), EvaluationError> {
        self.grow(additional)
    }

    fn output_resource(&self) -> CapacityResource {
        CapacityResource::ResultSet
    }
}

impl OutputReservation for WorkingPermit {
    fn grow_output(&mut self, additional: usize) -> Result<(), EvaluationError> {
        self.grow(additional)
    }

    fn output_resource(&self) -> CapacityResource {
        CapacityResource::WorkingSet
    }
}

/// Projects Dataset output columns into a result-owned finding.
pub(crate) fn project_dataset_outputs(
    output_names: &[String],
    domain: Option<&str>,
    batches: &[RecordBatch],
    metadata: &engine::TableMetadata,
    budget: &Budget,
    permit: &mut ResultPermit,
) -> ProjectionResult<Vec<DatasetOutputValue>> {
    project_dataset_outputs_impl(output_names, domain, batches, metadata, budget, permit)
}

/// Projects Dataset output columns into working storage for an
/// intermediate aggregation that must not inflate the final result set.
pub(crate) fn project_dataset_outputs_working(
    output_names: &[String],
    domain: Option<&str>,
    batches: &[RecordBatch],
    metadata: &engine::TableMetadata,
    budget: &Budget,
    permit: &mut WorkingPermit,
) -> ProjectionResult<Vec<DatasetOutputValue>> {
    project_dataset_outputs_impl(output_names, domain, batches, metadata, budget, permit)
}

/// Resolves `Output Variables` for a Dataset finding, then projects
/// each column in one second pass over the caller's batches: borrowed
/// cells sort by `(text, global_row)`, contiguous equal texts group
/// into contributors, and groups order by their first occurrence.
/// Reservation space is reserved before any owned copy.
fn project_dataset_outputs_impl(
    output_names: &[String],
    domain: Option<&str>,
    batches: &[RecordBatch],
    metadata: &engine::TableMetadata,
    budget: &Budget,
    permit: &mut impl OutputReservation,
) -> ProjectionResult<Vec<DatasetOutputValue>> {
    let output_resource = permit.output_resource();
    // `--NAME` expansion is needed only now: a Dataset output column
    // reference resolves against the selected dataset's domain, and a
    // missing domain is incomplete only because a failure exists.
    let (resolved_names, outputs) =
        resolve_output_columns(output_names, domain, metadata, Sensitivity::Dataset, None)
            .map_err(|diagnostic| (ExecutionStatus::Incomplete, diagnostic))?;

    let _total_rows = batches
        .iter()
        .try_fold(0usize, |total, batch| total.checked_add(batch.num_rows()))
        .ok_or_else(|| {
            projection_error(&EvaluationError::CapacityExceeded {
                resource: CapacityResource::WorkingSet,
                needed: usize::MAX,
                limit: usize::MAX,
            })
        })?;

    // The output vector's slot count is known up front: charge the
    // exact capacity once instead of geometric growth per value.
    let result_capacity = || {
        projection_error(&EvaluationError::CapacityExceeded {
            resource: output_resource,
            needed: usize::MAX,
            limit: usize::MAX,
        })
    };
    let slots = resolved_names
        .len()
        .checked_mul(size_of::<DatasetOutputValue>())
        .filter(|bytes| *bytes <= isize::MAX as usize)
        .ok_or_else(&result_capacity)?;
    OutputReservation::grow_output(permit, slots)
        .map_err(|error| (status_of(&error), (&error).into()))?;
    let mut values: Vec<DatasetOutputValue> = Vec::new();
    values
        .try_reserve_exact(resolved_names.len())
        .map_err(|_| {
            projection_error(&EvaluationError::Backend {
                reason: "result vector allocation failed".to_string(),
            })
        })?;

    for (name, output) in resolved_names.iter().zip(&outputs) {
        let ResolvedOutput::Column(index) = *output else {
            unreachable!("no lists resolve here")
        };
        // Working space follows the number of contributing cells. A
        // text-list row contributes one cell per non-empty element,
        // while ordinary scalar columns contribute at most one per row.
        let mut cell_count = 0usize;
        for batch in batches {
            let array = batch.column(index).as_ref();
            for row in 0..batch.num_rows() {
                if array.is_null(row) {
                    continue;
                }
                let count = if matches!(
                    array.data_type(),
                    DataType::List(field) if field.data_type() == &DataType::Utf8
                ) {
                    let list = array.as_any().downcast_ref::<ListArray>().ok_or_else(|| {
                        projection_error(&EvaluationError::InvalidOutcome {
                            reason: "output column type changed between checks".to_string(),
                        })
                    })?;
                    let values = list
                        .values()
                        .as_any()
                        .downcast_ref::<StringArray>()
                        .ok_or_else(|| {
                            projection_error(&EvaluationError::InvalidOutcome {
                                reason: "output list type changed between checks".to_string(),
                            })
                        })?;
                    let offsets = list.value_offsets();
                    let start = offsets[row] as usize;
                    let end = offsets[row + 1] as usize;
                    (start..end)
                        .filter(|element| {
                            !values.is_null(*element) && !values.value(*element).is_empty()
                        })
                        .count()
                } else {
                    1
                };
                cell_count = cell_count.checked_add(count).ok_or_else(|| {
                    projection_error(&EvaluationError::CapacityExceeded {
                        resource: CapacityResource::WorkingSet,
                        needed: usize::MAX,
                        limit: usize::MAX,
                    })
                })?;
            }
        }
        let staging = cell_count
            .checked_mul(size_of::<ProjectedCell>())
            .and_then(|bytes| {
                bytes.checked_add(cell_count.checked_mul(size_of::<(usize, usize, usize)>())?)
            })
            .filter(|bytes| *bytes <= isize::MAX as usize)
            .ok_or_else(|| {
                projection_error(&EvaluationError::CapacityExceeded {
                    resource: CapacityResource::WorkingSet,
                    needed: usize::MAX,
                    limit: usize::MAX,
                })
            })?;
        let mut working = budget
            .reserve_working(staging)
            .map_err(|error| (ExecutionStatus::Error, (&error).into()))?;
        let mut cells: Vec<ProjectedCell<'_>> = Vec::new();
        cells.try_reserve_exact(cell_count).map_err(|_| {
            projection_error(&EvaluationError::Backend {
                reason: "projection staging allocation failed".to_string(),
            })
        })?;

        let mut global_base = 0usize;
        let mut sequence = 0usize;
        for (batch_ordinal, batch) in batches.iter().enumerate() {
            let array = batch.column(index).as_ref();
            for row in 0..batch.num_rows() {
                if matches!(
                    array.data_type(),
                    DataType::List(field) if field.data_type() == &DataType::Utf8
                ) {
                    if array.is_null(row) {
                        continue;
                    }
                    let list = array.as_any().downcast_ref::<ListArray>().ok_or_else(|| {
                        projection_error(&EvaluationError::InvalidOutcome {
                            reason: "output column type changed between checks".to_string(),
                        })
                    })?;
                    let values = list
                        .values()
                        .as_any()
                        .downcast_ref::<StringArray>()
                        .ok_or_else(|| {
                            projection_error(&EvaluationError::InvalidOutcome {
                                reason: "output list type changed between checks".to_string(),
                            })
                        })?;
                    let offsets = list.value_offsets();
                    let start = offsets[row] as usize;
                    let end = offsets[row + 1] as usize;
                    for element in start..end {
                        if values.is_null(element) || values.value(element).is_empty() {
                            continue;
                        }
                        cells.push((
                            Cow::Borrowed(values.value(element)),
                            RowOrigin {
                                batch_ordinal,
                                row_in_batch: row,
                                global_row: global_base + row,
                            },
                            sequence,
                        ));
                        sequence += 1;
                    }
                    continue;
                }
                match dataset_output_cell(array, row).map_err(|error| projection_error(&error))? {
                    DatasetCell::Missing => {}
                    DatasetCell::NonFinite => {
                        return Err((
                            ExecutionStatus::Incomplete,
                            output_diagnostic(format!(
                                "output variable {name:?} has a non-finite numeric cell"
                            )),
                        ));
                    }
                    DatasetCell::Value(text) if text.is_empty() => {}
                    DatasetCell::Value(text) => {
                        if let Cow::Owned(owned) = &text {
                            working
                                .grow(owned.len() + OWNED_OVERHEAD)
                                .map_err(|error| (ExecutionStatus::Error, (&error).into()))?;
                        }
                        cells.push((
                            text,
                            RowOrigin {
                                batch_ordinal,
                                row_in_batch: row,
                                global_row: global_base + row,
                            },
                            sequence,
                        ));
                        sequence += 1;
                    }
                }
            }
            global_base = global_base.checked_add(batch.num_rows()).ok_or_else(|| {
                projection_error(&EvaluationError::CapacityExceeded {
                    resource: CapacityResource::WorkingSet,
                    needed: usize::MAX,
                    limit: usize::MAX,
                })
            })?;
        }

        values.push(format_dataset_cells_impl(name, &mut cells, None, permit)?);
    }
    Ok(values)
}

/// Groups one output column's borrowed cells — sorted by
/// `(text, global_row)` — into a [`DatasetOutputValue`]: contiguous
/// equal texts form contributors ordered by first occurrence, and
/// the joined value escapes `\` and `,`. `source_dataset_id` marks
/// the joined table a `Match Datasets` finding's cells came from.
/// Result space is reserved before any owned copy.
pub(crate) fn format_dataset_cells(
    name: &str,
    cells: &mut Vec<ProjectedCell<'_>>,
    source_dataset_id: Option<Arc<str>>,
    permit: &mut ResultPermit,
) -> ProjectionResult<DatasetOutputValue> {
    format_dataset_cells_impl(name, cells, source_dataset_id, permit)
}

fn format_dataset_cells_impl(
    name: &str,
    cells: &mut Vec<ProjectedCell<'_>>,
    source_dataset_id: Option<Arc<str>>,
    permit: &mut impl OutputReservation,
) -> ProjectionResult<DatasetOutputValue> {
    let output_resource = permit.output_resource();
    let result_capacity = || {
        projection_error(&EvaluationError::CapacityExceeded {
            resource: output_resource,
            needed: usize::MAX,
            limit: usize::MAX,
        })
    };
    cells.sort_unstable_by(|a, b| a.0.as_ref().cmp(b.0.as_ref()).then_with(|| a.2.cmp(&b.2)));
    // Group boundaries as (first-seen sequence, start, end); each
    // group's earliest contribution orders it in first-occurrence order.
    let mut groups: Vec<(usize, usize, usize)> = Vec::new();
    groups.try_reserve_exact(cells.len()).map_err(|_| {
        projection_error(&EvaluationError::Backend {
            reason: "projection grouping allocation failed".to_string(),
        })
    })?;
    let mut start = 0;
    while start < cells.len() {
        let mut end = start + 1;
        while end < cells.len() && cells[end].0 == cells[start].0 {
            end += 1;
        }
        groups.push((cells[start].2, start, end));
        start = end;
    }
    groups.sort_unstable_by_key(|group| group.0);

    // Size the owned result before copying: contributor slots,
    // origin vectors, copied texts, the output name, the source id,
    // and the escaped joined string.
    let copied_text = groups
        .iter()
        .try_fold(0usize, |acc, group| {
            acc.checked_add(cells[group.1].0.len())
                .and_then(|total| total.checked_add(OWNED_OVERHEAD))
        })
        .ok_or_else(&result_capacity)?;
    let joined_len = groups
        .iter()
        .enumerate()
        .try_fold(0usize, |acc, (i, group)| {
            acc.checked_add(escaped_len(cells[group.1].0.as_ref()))
                .and_then(|total| total.checked_add(usize::from(i > 0) * 2))
        })
        .ok_or_else(&result_capacity)?;
    let bytes = groups
        .len()
        .checked_mul(size_of::<DatasetContributor>())
        .zip(cells.len().checked_mul(size_of::<RowOrigin>()))
        .and_then(|(a, b)| a.checked_add(b))
        .and_then(|total| {
            total
                .checked_add(copied_text)
                .and_then(|total| total.checked_add(joined_len))
                .and_then(|total| total.checked_add(OWNED_OVERHEAD))
                .and_then(|total| total.checked_add(name.len() + OWNED_OVERHEAD))
                .and_then(|total| {
                    total.checked_add(
                        source_dataset_id
                            .as_ref()
                            .map_or(0, |id| id.len() + OWNED_OVERHEAD),
                    )
                })
        })
        .ok_or_else(&result_capacity)?;
    OutputReservation::grow_output(permit, bytes)
        .map_err(|error| (status_of(&error), (&error).into()))?;

    let mut joined = String::new();
    joined.try_reserve_exact(joined_len).map_err(|_| {
        projection_error(&EvaluationError::Backend {
            reason: "joined value allocation failed".to_string(),
        })
    })?;
    let mut contributions = Vec::new();
    contributions.try_reserve_exact(groups.len()).map_err(|_| {
        projection_error(&EvaluationError::Backend {
            reason: "contribution vector allocation failed".to_string(),
        })
    })?;
    for (position, &(_, start, end)) in groups.iter().enumerate() {
        if position > 0 {
            joined.push_str(", ");
        }
        escape_into(cells[start].0.as_ref(), &mut joined);
        let mut rows = Vec::new();
        rows.try_reserve_exact(end - start).map_err(|_| {
            projection_error(&EvaluationError::Backend {
                reason: "contributor rows allocation failed".to_string(),
            })
        })?;
        rows.extend(cells[start..end].iter().map(|cell| cell.1));
        rows.dedup();
        contributions.push(DatasetContributor {
            value: Arc::from(cells[start].0.as_ref()),
            rows,
            source_dataset_id: None,
        });
    }
    Ok(DatasetOutputValue {
        name: Arc::from(name),
        value: joined,
        contributions,
        source_dataset_id,
    })
}

/// Builds the Dataset output projection of a guarded missing column.
/// The sentinel is a schema fact rather than a cell produced by any
/// row, so its single contribution intentionally carries no row
/// origins. The caller reserves the output-vector slot together with
/// the other column outputs; this reservation covers the contribution
/// slot and owned sentinel payloads before allocation.
pub(crate) fn missing_column_dataset_output(
    name: &str,
    permit: &mut ResultPermit,
) -> ProjectionResult<DatasetOutputValue> {
    const SENTINEL: &str = term_columns::ABSENT_COLUMN_TEXT;
    let bytes = size_of::<DatasetContributor>()
        .checked_add(SENTINEL.len() + OWNED_OVERHEAD)
        .and_then(|total| total.checked_add(SENTINEL.len() + OWNED_OVERHEAD))
        .and_then(|total| total.checked_add(name.len() + OWNED_OVERHEAD))
        .ok_or_else(|| {
            projection_error(&EvaluationError::CapacityExceeded {
                resource: CapacityResource::ResultSet,
                needed: usize::MAX,
                limit: usize::MAX,
            })
        })?;
    OutputReservation::grow_output(permit, bytes)
        .map_err(|error| (status_of(&error), (&error).into()))?;
    let mut contributions = Vec::new();
    contributions.try_reserve_exact(1).map_err(|_| {
        projection_error(&EvaluationError::Backend {
            reason: "guarded missing-column output allocation failed".to_string(),
        })
    })?;
    contributions.push(DatasetContributor {
        value: Arc::from(SENTINEL),
        rows: Vec::new(),
        source_dataset_id: None,
    });
    Ok(DatasetOutputValue {
        name: Arc::from(name),
        value: SENTINEL.to_string(),
        contributions,
        source_dataset_id: None,
    })
}

/// Builds the `Skip` diagnostic for a scope exclusion, naming the
/// selector that rejected the dataset.
pub(crate) fn scope_skip_diagnostic(
    classes: &Selector,
    class: Option<&str>,
    domains_excluded: bool,
    domain: Option<&str>,
) -> RuleDiagnostic {
    if !domains_excluded {
        let message = match (classes, class) {
            (Selector::Never, _) => "the rule excludes every class".to_string(),
            (_, Some(class)) => {
                format!("dataset class {class:?} is outside the rule's class scope")
            }
            (_, None) => "the dataset carries no class the rule's scope accepts".to_string(),
        };
        RuleDiagnostic {
            code: "out_of_scope",
            message,
            path: Some("Scope.Classes".to_string()),
            line: None,
            column: None,
        }
    } else {
        let message = match domain {
            Some(domain) => {
                format!("dataset domain {domain:?} is outside the rule's domain scope")
            }
            None => "the dataset carries no domain the rule's scope accepts".to_string(),
        };
        RuleDiagnostic {
            code: "out_of_scope",
            message,
            path: Some("Scope.Domains".to_string()),
            line: None,
            column: None,
        }
    }
}

/// Builds the `Skip` diagnostic for a `Subclasses`,
/// `Data Structures`, `Datasets`, or `Dataset or Domain or Item
/// Group` exclusion.
pub(crate) fn adjunct_skip_diagnostic(
    path: &str,
    attribute: &str,
    value: Option<&str>,
) -> RuleDiagnostic {
    let message = match value {
        Some(value) => {
            format!("dataset {attribute} {value:?} is outside the rule's scope at {path}")
        }
        None => format!("the dataset carries no {attribute} the rule's scope accepts"),
    };
    RuleDiagnostic {
        code: "out_of_scope",
        message,
        path: Some(path.to_string()),
        line: None,
        column: None,
    }
}

/// Builds the `Skip` diagnostic for a `Use Case` exclusion: the
/// declared TIG substandard's domain list rejects the dataset's
/// domain.
pub(crate) fn use_case_skip_diagnostic(domain: Option<&str>) -> RuleDiagnostic {
    let message = match domain {
        Some(domain) => format!(
            "dataset domain {domain:?} is outside the rule's use case scope for the \
             declared TIG substandard"
        ),
        None => "the dataset carries no domain the rule's use case scope accepts".to_string(),
    };
    RuleDiagnostic {
        code: "out_of_scope",
        message,
        path: Some("Scope.Use Case".to_string()),
        line: None,
        column: None,
    }
}
/// The aggregated Check outcome over scanned rows: any failure is
/// `Fail`; otherwise zero scanned rows or any `Skip` row is `Skip`;
/// only then `Pass`.
pub(crate) fn aggregate_outcome(saw_fail: bool, saw_rows: bool, saw_skip: bool) -> CheckOutcome {
    if saw_fail {
        CheckOutcome::Fail
    } else if !saw_rows || saw_skip {
        CheckOutcome::Skip
    } else {
        CheckOutcome::Pass
    }
}

/// The diagnostic carried by a `Skip` outcome: no rows scanned, or
/// indeterminate rows.
pub(crate) fn skip_diagnostic(saw_rows: bool) -> RuleDiagnostic {
    RuleDiagnostic {
        code: if saw_rows {
            "row_skipped"
        } else {
            "empty_input"
        },
        message: if saw_rows {
            "one or more rows evaluated to skip".to_string()
        } else {
            "the dataset contains no rows".to_string()
        },
        path: None,
        line: None,
        column: None,
    }
}

/// The scope decision for one dataset, made before any Arrow access:
/// `Some` carries the `Skip`/`Incomplete` report, `None` means the
/// rule applies to the entry.
pub(crate) fn scope_report(
    target: DatasetEntry<'_>,
    scope: &ScopeSpec,
    context: ScopeContext,
    rule_id: Option<&str>,
) -> Option<RuleReport> {
    let class = target.class();
    let domain = target.domain();
    let class_verdict = scope.classes.class_verdict(class);
    let domain_verdict = scope.domains_verdict(target);
    // `Use Case` resolves the context domain — the declared parent
    // domain on a derived-kind dataset, the plain domain otherwise.
    let context_domain = target.context_domain();
    let use_case_verdict =
        context.use_case_verdict(scope.use_cases.as_deref().unwrap_or(&[]), context_domain);
    // A definite rejection by any selector wins over an undecidable
    // one; `Classes` then `Domains` keep their message precedence.
    if class_verdict == Verdict::Excluded || domain_verdict == Verdict::Excluded {
        return Some(RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id: rule_id.map(str::to_string),
            dataset_id: target.id().to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(CheckOutcome::Skip),
            diagnostic: Some(scope_skip_diagnostic(
                &scope.classes,
                class,
                domain_verdict == Verdict::Excluded,
                domain,
            )),
            findings: Findings::Record(Vec::new()),
            result_permit: None,
            matched_dataset_id: None,
        });
    }
    let adjunct_verdicts = [
        (
            scope.subclasses_verdict(target),
            "Scope.Subclasses",
            "subclass",
            target.subclass(),
        ),
        (
            scope.data_structures_verdict(target),
            "Scope.Data Structures",
            "data structure",
            target.data_structure(),
        ),
        (
            scope.datasets_verdict(target),
            "Scope.Datasets",
            "dataset name",
            target.name().or_else(|| target.domain()),
        ),
        (
            scope.dataset_or_domain_verdict(target),
            "Scope.Dataset or Domain or Item Group",
            "dataset, domain, or item group",
            target
                .name()
                .or_else(|| target.domain())
                .or_else(|| target.item_group_oid()),
        ),
    ];
    for (verdict, path, attribute, value) in adjunct_verdicts {
        if verdict == Verdict::Excluded {
            return Some(RuleReport {
                rule_metadata: crate::RuleMetadata::default(),
                rule_id: rule_id.map(str::to_string),
                dataset_id: target.id().to_string(),
                status: ExecutionStatus::Succeeded,
                outcome: Some(CheckOutcome::Skip),
                diagnostic: Some(adjunct_skip_diagnostic(path, attribute, value)),
                findings: Findings::Record(Vec::new()),
                result_permit: None,
                matched_dataset_id: None,
            });
        }
    }
    if use_case_verdict == Verdict::Excluded {
        return Some(RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id: rule_id.map(str::to_string),
            dataset_id: target.id().to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(CheckOutcome::Skip),
            diagnostic: Some(use_case_skip_diagnostic(context_domain)),
            findings: Findings::Record(Vec::new()),
            result_permit: None,
            matched_dataset_id: None,
        });
    }
    if use_case_verdict == Verdict::Unknown {
        return Some(RuleReport::failure(
            target.id(),
            rule_id.map(str::to_string),
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "missing_scope_attribute",
                message: "the rule's use case scope requires a declared TIG substandard the \
                          evaluation does not supply"
                    .to_string(),
                path: Some("Scope.Use Case".to_string()),
                line: None,
                column: None,
            },
        ));
    }
    None
}

pub(crate) fn record_report(
    rule_id: Option<String>,
    dataset_id: &str,
    collector: FindingCollector<'_>,
) -> RuleReport {
    let outcome = aggregate_outcome(
        !collector.findings.is_empty(),
        collector.saw_rows,
        collector.saw_skip,
    );
    let FindingCollector {
        findings,
        permit,
        saw_rows,
        ..
    } = collector;
    RuleReport {
        rule_metadata: crate::RuleMetadata::default(),
        rule_id,
        dataset_id: dataset_id.to_string(),
        status: ExecutionStatus::Succeeded,
        outcome: Some(outcome),
        diagnostic: (outcome == CheckOutcome::Skip).then(|| skip_diagnostic(saw_rows)),
        result_permit: (!findings.is_empty()).then_some(permit),
        matched_dataset_id: None,
        findings: Findings::Record(findings),
    }
}

/// The whole-batch rejection shape: no per-dataset reports, recorded
/// sensitivity, or message. Used for rejected definitions and unsupported
/// rule-wide reporting modes.
pub(crate) fn rejected_submission(
    rule_id: Option<String>,
    status: ExecutionStatus,
    diagnostic: RuleDiagnostic,
    rule_metadata: crate::RuleMetadata,
) -> SubmissionReport {
    SubmissionReport {
        rule_metadata,
        rule_id,
        sensitivity: None,
        message: None,
        status,
        diagnostic: Some(diagnostic),
        reports: Vec::new(),
        domain_tables: Vec::new(),
        define_presence: None,
        study: None,
    }
}

pub(crate) fn reject_typed_diagnostics(
    id: Option<String>,
    diagnostics: Vec<crate::rule::ir::DefinitionDiagnostic>,
    rule_metadata: crate::RuleMetadata,
) -> Option<SubmissionReport> {
    let index = diagnostics
        .iter()
        .position(|diagnostic| diagnostic.code == "invalid_definition")
        .unwrap_or(0);
    let diagnostic = diagnostics.into_iter().nth(index)?;
    Some(rejected_submission(
        id,
        if diagnostic.code == "unsupported_definition" {
            ExecutionStatus::Unsupported
        } else {
            ExecutionStatus::Error
        },
        RuleDiagnostic {
            code: diagnostic.code,
            message: diagnostic.message,
            path: Some(diagnostic.path),
            line: diagnostic.position.map(|(line, _)| line),
            column: diagnostic.position.map(|(_, column)| column),
        },
        rule_metadata,
    ))
}

pub(crate) fn evaluate_typed_for_entries<E>(
    rule: &crate::rule::ir::TypedRule,
    entries: &[DatasetEntry<'_>],
    references: &ReferenceData,
    budget: &Budget,
    load_table: impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
) -> Result<SubmissionReport, E> {
    let inventory = match Inventory::from_entries(entries) {
        Ok(inventory) => inventory,
        Err(error) => {
            return Ok(SubmissionReport {
                rule_metadata: rule.metadata.clone(),
                rule_id: rule.id.clone(),
                sensitivity: Some(rule.sensitivity),
                message: Some(rule.message.clone()),
                status: ExecutionStatus::Error,
                diagnostic: Some(RuleDiagnostic {
                    code: "invalid_inventory",
                    message: error.to_string(),
                    path: None,
                    line: None,
                    column: None,
                }),
                reports: Vec::new(),
                domain_tables: Vec::new(),
                define_presence: None,
                study: None,
            });
        }
    };
    let mut report = crate::rule::eval::pipeline::evaluate_with_domains(
        rule, &inventory, references, budget, load_table,
    )?;
    report.set_rule_metadata(rule.metadata.clone());
    Ok(report)
}

/// The shared engine behind [`evaluate_rule_on_submission`]: parse the
/// definition once, validate the inventory, decide every entry's scope
/// from metadata alone, and evaluate each in-scope entry against one
/// shared table cache. A rejected definition or inventory carries no
/// per-dataset reports.
pub(crate) fn evaluate_rule_for_entries<E>(
    yaml: &str,
    entries: &[DatasetEntry<'_>],
    references: &ReferenceData,
    budget: &Budget,
    format: yaml::RuleFormat,
    load_table: impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
) -> Result<SubmissionReport, E> {
    let load = match yaml::parse_typed_rule_with_format(yaml, format) {
        Ok(load) => load,
        Err(rejection) => {
            let mut diagnostic = RuleDiagnostic::from(rejection.reason);
            let status = if rejection.unsupported {
                diagnostic.code = "unsupported_definition";
                ExecutionStatus::Unsupported
            } else {
                ExecutionStatus::Error
            };
            return Ok(rejected_submission(
                rejection.rule_id,
                status,
                diagnostic,
                rejection.metadata,
            ));
        }
    };
    let metadata = load.rule.metadata.clone();
    if let Some(report) = reject_typed_diagnostics(load.rule.id.clone(), load.diagnostics, metadata)
    {
        return Ok(report);
    }
    evaluate_typed_for_entries(&load.rule, entries, references, budget, load_table)
}

/// One loader call per dataset ID: cached `Ok(None)` ("not provided")
/// is never re-fetched, and errors propagate unchanged. Created once
/// per entry point — across every target in a submission batch — and
/// shared by Record Data operation sources and Match joins.
pub(crate) struct TableCache<F> {
    load_table: F,
    tables: HashMap<String, Option<Vec<RecordBatch>>>,
}

impl<F, E> TableCache<F>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    pub(crate) fn new(load_table: F) -> Self {
        Self {
            load_table,
            tables: HashMap::new(),
        }
    }

    pub(crate) fn get(&mut self, id: &str) -> Result<Option<&Vec<RecordBatch>>, E> {
        if !self.tables.contains_key(id) {
            let batches = (self.load_table)(id)?;
            self.tables.insert(id.to_string(), batches);
        }
        Ok(self.tables[id].as_ref())
    }

    /// An already-fetched table; every caller loads through `get`
    /// first, so `None` is unreachable on that path.
    pub(crate) fn table(&self, id: &str) -> Option<&Vec<RecordBatch>> {
        self.tables.get(id).and_then(Option::as_ref)
    }
}

/// Assembles a `Sensitivity: Dataset` `Match Datasets` finding from
/// the retained failing pairs: distinct left origins become
/// `failing_rows`, the pairs themselves `matched_rows`, and each
/// declared output projects its unique source origins — borrowed
/// from whichever joined table the column read — through the shared
/// grouping formatter. A `$id` output is a typed scalar value.
#[allow(clippy::too_many_arguments)]
pub(crate) fn matched_dataset_finding<'a>(
    target_id: &'a str,
    right_id: &'a str,
    message: &'a str,
    resolved_names: &[String],
    outputs: &[ResolvedOutput<'a>],
    pairs: Vec<MatchedDatasetRow>,
    columns: &JoinedColumns,
    left: &'a [RecordBatch],
    right: &'a [RecordBatch],
    budget: &Budget,
    permit: &mut ResultPermit,
) -> ProjectionResult<DatasetFinding> {
    // Borrowed-cell staging is bounded by the pair count per side —
    // cells plus their group-boundary tuples.
    let staging = pairs
        .len()
        .checked_mul(size_of::<ProjectedCell>())
        .and_then(|bytes| {
            bytes.checked_add(
                pairs
                    .len()
                    .checked_mul(size_of::<(usize, usize, usize)>())?,
            )
        })
        .filter(|bytes| *bytes <= isize::MAX as usize)
        .ok_or_else(|| {
            projection_error(&EvaluationError::CapacityExceeded {
                resource: CapacityResource::WorkingSet,
                needed: usize::MAX,
                limit: usize::MAX,
            })
        })?;
    let mut working = budget
        .reserve_working(staging)
        .map_err(|error| (ExecutionStatus::Error, (&error).into()))?;

    // Distinct left origins keep join order: a left row's pairs are
    // contiguous, so it counts once.
    let mut failing_rows: Vec<RowOrigin> = Vec::new();
    for pair in &pairs {
        if failing_rows.last() != Some(&pair.left) {
            grow_vec(&mut failing_rows, permit).map_err(|error| projection_error(&error))?;
            failing_rows.push(pair.left);
        }
    }

    let mut values = Vec::new();
    let mut scalar_values = Vec::new();
    for (name, output) in resolved_names.iter().zip(outputs) {
        match output {
            ResolvedOutput::Column(index) => {
                let (is_right, source_index) = columns.source_of(*index);
                let (side_id, batches) = if is_right {
                    (right_id, right)
                } else {
                    (target_id, left)
                };
                let mut cells: Vec<ProjectedCell<'_>> = Vec::with_capacity(pairs.len());
                for pair in &pairs {
                    let origin = if is_right {
                        pair.right
                    } else {
                        Some(pair.left)
                    };
                    let Some(origin) = origin else {
                        continue;
                    };
                    let array = batches[origin.batch_ordinal].column(source_index).as_ref();
                    match dataset_output_cell(array, origin.row_in_batch)
                        .map_err(|error| projection_error(&error))?
                    {
                        DatasetCell::Missing => {}
                        DatasetCell::NonFinite => {
                            return Err((
                                ExecutionStatus::Incomplete,
                                output_diagnostic(format!(
                                    "output variable {name:?} has a non-finite numeric cell"
                                )),
                            ));
                        }
                        DatasetCell::Value(text) if text.is_empty() => {}
                        DatasetCell::Value(text) => {
                            if let Cow::Owned(owned) = &text {
                                working
                                    .grow(owned.len() + OWNED_OVERHEAD)
                                    .map_err(|error| (ExecutionStatus::Error, (&error).into()))?;
                            }
                            cells.push((text, origin, origin.global_row));
                        }
                    }
                }
                // Unique source origins only: a row shared by several
                // pairs contributes its cell once.
                cells.sort_unstable_by_key(|cell| cell.1.global_row);
                cells.dedup_by_key(|cell| cell.1.global_row);
                permit
                    .grow(side_id.len() + OWNED_OVERHEAD)
                    .map_err(|error| (status_of(&error), (&error).into()))?;
                grow_vec(&mut values, permit).map_err(|error| projection_error(&error))?;
                values.push(format_dataset_cells(
                    name,
                    &mut cells,
                    Some(Arc::from(side_id)),
                    permit,
                )?);
            }
            ResolvedOutput::NumericList {
                members,
                source_dataset_id,
            } => {
                let bytes = name.len()
                    + numeric_distinct_payload_bytes(members)
                    + source_dataset_id.map_or(0, str::len)
                    + 2 * OWNED_OVERHEAD;
                permit
                    .grow(bytes)
                    .map_err(|error| projection_error(&error))?;
                grow_vec(&mut scalar_values, permit).map_err(|error| projection_error(&error))?;
                scalar_values.push(DatasetScalarValue {
                    name: Arc::from(name.as_str()),
                    value: numeric_distinct_output(members),
                    source_dataset_id: source_dataset_id.map(Arc::from),
                });
            }
            ResolvedOutput::Text(text) => {
                let bytes = name.len() + text.map_or(0, |text| text.len()) + 2 * OWNED_OVERHEAD;
                permit
                    .grow(bytes)
                    .map_err(|error| (status_of(&error), (&error).into()))?;
                grow_vec(&mut scalar_values, permit).map_err(|error| projection_error(&error))?;
                scalar_values.push(DatasetScalarValue {
                    name: Arc::from(name.as_str()),
                    value: text.map_or(OutputValue::Null, |text| {
                        OutputValue::Text(text.to_string())
                    }),
                    source_dataset_id: None,
                });
            }
            ResolvedOutput::Scalar {
                value,
                source_dataset_id,
            } => {
                let bytes = name.len()
                    + scalar_payload_bytes(value)
                    + source_dataset_id.map_or(0, str::len)
                    + 2 * OWNED_OVERHEAD;
                permit
                    .grow(bytes)
                    .map_err(|error| projection_error(&error))?;
                grow_vec(&mut scalar_values, permit).map_err(|error| projection_error(&error))?;
                scalar_values.push(DatasetScalarValue {
                    name: Arc::from(name.as_str()),
                    value: clone_scalar_output(value),
                    source_dataset_id: source_dataset_id.map(Arc::from),
                });
            }
            _ => unreachable!("a matched Dataset output is a column or typed row-invariant result"),
        }
    }

    let shared = target_id.len() + message.len() + 2 * OWNED_OVERHEAD + size_of::<DatasetFinding>();
    permit
        .grow(shared)
        .map_err(|error| (status_of(&error), (&error).into()))?;
    Ok(DatasetFinding {
        dataset_id: Arc::from(target_id),
        message: Arc::from(message),
        failing_rows,
        matched_rows: pairs,
        values,
        scalar_values,
        variable_findings: Vec::new(),
    })
}

/// The `no_matched_rows`/`skip` diagnostic a joined evaluation
/// reports when the check outcome is `Skip`: a nonempty left with no
/// join pairs yields no spans at all, which is an unmatched join
/// rather than an empty input.
pub(crate) fn matched_skip_diagnostic(
    saw_rows: bool,
    left_has_rows: bool,
    right_id: &str,
    spec_path: &str,
    outcome: CheckOutcome,
) -> Option<RuleDiagnostic> {
    (outcome == CheckOutcome::Skip).then(|| {
        if saw_rows || !left_has_rows {
            skip_diagnostic(saw_rows)
        } else {
            RuleDiagnostic {
                code: "no_matched_rows",
                message: format!("the join produced no rows for match dataset {right_id:?}"),
                path: Some(spec_path.to_string()),
                line: None,
                column: None,
            }
        }
    })
}

/// Assembles the `Sensitivity: Record` — or pre-regroup `Group` —
/// report of a `Match Datasets` scan from the collected findings.
pub(crate) fn matched_record_report(
    rule_id: Option<String>,
    dataset_id: &str,
    right_id: &str,
    spec_path: &str,
    left_has_rows: bool,
    collector: FindingCollector<'_>,
) -> RuleReport {
    let outcome = aggregate_outcome(
        !collector.findings.is_empty(),
        collector.saw_rows,
        collector.saw_skip,
    );
    let FindingCollector {
        findings,
        permit,
        saw_rows,
        ..
    } = collector;
    RuleReport {
        rule_metadata: crate::RuleMetadata::default(),
        rule_id,
        dataset_id: dataset_id.to_string(),
        status: ExecutionStatus::Succeeded,
        outcome: Some(outcome),
        diagnostic: matched_skip_diagnostic(saw_rows, left_has_rows, right_id, spec_path, outcome),
        result_permit: (!findings.is_empty()).then_some(permit),
        findings: Findings::Record(findings),
        matched_dataset_id: Some(Arc::from(right_id)),
    }
}

/// Assembles the `Sensitivity: Dataset` report of a `Match Datasets`
/// scan: an empty pair set reports the bare outcome, otherwise the
/// retained failing pairs become one finding whose outputs project
/// from the original tables.
#[allow(clippy::too_many_arguments)]
pub(crate) fn matched_dataset_report<'a>(
    rule_id: Option<String>,
    dataset_id: &str,
    right_id: &str,
    spec_path: &str,
    left_has_rows: bool,
    message: &str,
    resolved_names: &[String],
    outputs: &[ResolvedOutput<'a>],
    collector: MatchedDatasetCollector,
    columns: &JoinedColumns,
    left: &'a [RecordBatch],
    right: &'a [RecordBatch],
    budget: &Budget,
) -> Result<RuleReport, (ExecutionStatus, RuleDiagnostic)> {
    let outcome = aggregate_outcome(
        !collector.pairs.is_empty(),
        collector.saw_rows,
        collector.saw_skip,
    );
    let MatchedDatasetCollector {
        pairs,
        saw_rows,
        mut permit,
        ..
    } = collector;
    let mut report = RuleReport {
        rule_metadata: crate::RuleMetadata::default(),
        rule_id,
        dataset_id: dataset_id.to_string(),
        status: ExecutionStatus::Succeeded,
        outcome: Some(outcome),
        diagnostic: matched_skip_diagnostic(saw_rows, left_has_rows, right_id, spec_path, outcome),
        result_permit: None,
        findings: Findings::Dataset(None),
        matched_dataset_id: Some(Arc::from(right_id)),
    };
    if pairs.is_empty() {
        return Ok(report);
    }
    let finding = matched_dataset_finding(
        dataset_id,
        right_id,
        message,
        resolved_names,
        outputs,
        pairs,
        columns,
        left,
        right,
        budget,
        &mut permit,
    )?;
    report.findings = Findings::Dataset(Some(finding));
    report.result_permit = Some(permit);
    Ok(report)
}

use crate::check::comparison::Operator;
use crate::core::error::EvaluationError;
use crate::core::outcome::RowOutcome;
use arrow_array::{Array, LargeStringArray, StringArray};
use arrow_schema::DataType;
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use regex::Regex;
use std::cmp::Ordering;
use std::sync::LazyLock;

const DATE_PATTERN_TEXT: &str = concat!(
    r"^(",
    r"(?P<year>-?[0-9]{4}|-)(-{1,2}(?P<month>1[0-2]|0[1-9]|-))?",
    r"(-{1,2}(?P<day>3[01]|0[1-9]|[12][0-9]|-))?",
    r"(T(?P<hour>2[0-3]|[01][0-9]|-)(:((?P<minute>[0-5][0-9]|-))",
    r"(:((?P<second>[0-5][0-9]|-))?(\.(?P<microsecond>[0-9]+))?)?)?",
    r"(?P<timezone>Z|[+-](2[0-3]|[01][0-9]):[0-5][0-9])?)?",
    r"(\/",
    r"(?P<interval_year>-?[0-9]{4}|-)(-{1,2}(?P<interval_month>1[0-2]|0[1-9]|-))?",
    r"(-{1,2}(?P<interval_day>3[01]|0[1-9]|[12][0-9]|-))?",
    r"(T(?P<interval_hour>2[0-3]|[01][0-9]|-)(:((?P<interval_minute>[0-5][0-9]|-))",
    r"(:((?P<interval_second>[0-5][0-9]|-))?(\.(?P<interval_microsecond>[0-9]+))?)?)?",
    r"(?P<interval_timezone>Z|[+-](2[0-3]|[01][0-9]):[0-5][0-9])?)?",
    r")?",
    r"|",
    r"-{4,8}T(?P<timeonly_hour>2[0-3]|[01][0-9]|-)(:((?P<timeonly_minute>[0-5][0-9]|-))",
    r"(:((?P<timeonly_second>[0-5][0-9]|-))?(\.(?P<timeonly_microsecond>[0-9]+))?)?)?",
    r"(?P<timeonly_timezone>Z|[+-](2[0-3]|[01][0-9]):[0-5][0-9])?",
    r")$"
);

static DATE_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(DATE_PATTERN_TEXT).expect("the date pattern compiles"));

const DURATION_PATTERN_TEXT: &str = concat!(
    r"\AP(?:",
    r"(?:(?:[0-9]+(?:[.,][0-9]*)?Y)?[,]?(?:[0-9]+(?:[.,][0-9]*)?M)?[,]?",
    r"(?:[0-9]+(?:[.,][0-9]*)?D)?[,]?(?:T(?:[0-9]+(?:[.,][0-9]*)?H)?[,]?",
    r"(?:[0-9]+(?:[.,][0-9]*)?M)?[,]?(?:[0-9]+(?:[.,][0-9]*)?S)?)?)?",
    r"|[0-9]+(?:[.,][0-9]*)?W)\z"
);

static DURATION_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(DURATION_PATTERN_TEXT).expect("the duration pattern compiles"));

const INTERVAL_DATE_PATTERN_TEXT: &str = concat!(
    r"\A(?P<year>-?[0-9]{4})",
    r"(?:--|-(?P<month>[0-9]{2})",
    r"(?:(?P<unknown_day>--)|-(?P<day>[0-9]{2})",
    r"(?:T(?:[01][0-9]|2[0-3]):[0-5][0-9](?::[0-5][0-9])?(?:\.[0-9]+)?",
    r"(?:Z|[+-](?:[0-9]{4}|[0-9]{2}:[0-5][0-9]))?)?)?)?\z"
);

static INTERVAL_DATE_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(INTERVAL_DATE_PATTERN_TEXT).expect("the interval date pattern compiles")
});

const COMPONENTS: usize = 7;
const YEAR: usize = 0;
const MONTH: usize = 1;
const DAY: usize = 2;
const HOUR: usize = 3;
const MINUTE: usize = 4;
const SECOND: usize = 5;
const MICROSECOND: usize = 6;
const DEFAULTS: [i64; COMPONENTS] = [1970, 1, 1, 0, 0, 0, 0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DateValidity {
    InvalidDate,
    InvalidDuration { negative: bool },
    InvalidDateInterval,
    IsCompleteDate,
    IsIncompleteDate,
}

/// The granularity a `Plan::date_*` comparison truncates both
/// operands to. `Auto` — the default — compares at the less
/// precise of the two operands' precisions; the named variants
/// compare only that component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DateComponent {
    /// Compare at the less precise side's precision — the shared
    /// component prefix of both operands (`"2023"` vs `"2023-05"`
    /// compares at year precision).
    #[default]
    Auto,
    /// Compare the calendar year only.
    Year,
    /// Compare the month component only.
    Month,
    /// Compare the day-of-month component only.
    Day,
    /// Compare the hour component only.
    Hour,
    /// Compare the minute component only.
    Minute,
    /// Compare the second component only.
    Second,
    /// Compare the microsecond component only.
    Microsecond,
}

impl DateComponent {
    pub(crate) fn from_name(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(Self::Auto),
            "year" => Some(Self::Year),
            "month" => Some(Self::Month),
            "day" => Some(Self::Day),
            "hour" => Some(Self::Hour),
            "minute" => Some(Self::Minute),
            "second" => Some(Self::Second),
            "microsecond" => Some(Self::Microsecond),
            _ => None,
        }
    }

    fn index(self) -> usize {
        match self {
            DateComponent::Auto => unreachable!("auto has no component index"),
            DateComponent::Year => YEAR,
            DateComponent::Month => MONTH,
            DateComponent::Day => DAY,
            DateComponent::Hour => HOUR,
            DateComponent::Minute => MINUTE,
            DateComponent::Second => SECOND,
            DateComponent::Microsecond => MICROSECOND,
        }
    }
}

impl std::str::FromStr for DateComponent {
    type Err = EvaluationError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_name(text).ok_or_else(|| EvaluationError::InvalidDefinition {
            reason: format!(
                "invalid date_component value {text:?}; expected one of \
                 [\"auto\", \"year\", \"month\", \"day\", \"hour\", \
                 \"minute\", \"second\", \"microsecond\"]"
            ),
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedDate {
    precision: Option<usize>,
    instant: Option<NaiveDateTime>,
}

impl ParsedDate {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let analysis = analyze(text);
        analysis.valid.then_some(Self {
            precision: analysis.precision,
            instant: analysis.instant,
        })
    }
}

/// The right-hand side of a `Plan::date_*` comparison: either a
/// column whose cells hold ISO 8601 dates or a fixed date literal,
/// parsed once at plan construction — a malformed literal is an
/// `InvalidDefinition` error from the `Plan::date_*` constructor.
#[derive(Debug, Clone)]
pub enum DateOperand {
    /// A column name resolved against the input table schema; each
    /// row's cell is analyzed as an ISO 8601 date — a missing,
    /// empty, or unparseable cell makes that row incomparable.
    Column(String),
    /// A fixed ISO 8601 date — partial forms like `"2023"` or
    /// `"2023-02"` are valid and carry their precision into
    /// [`DateComponent::Auto`] comparisons.
    Literal(String),
}

#[derive(Debug, Clone)]
pub(crate) enum ParsedDateOperand {
    Column(String),
    Literal(ParsedDate),
    /// A bound `$id` date-aggregate operand whose source held no
    /// valid value — compares like an always-empty cell: both-empty
    /// passes, exactly one present fails `date_not_equal_to`, and
    /// ordering operators pass.
    Missing,
}

#[derive(Debug, Clone)]
pub(crate) enum DateLeaf {
    Validity(DateValidity),
    Comparison {
        operator: Operator,
        component: DateComponent,
        operand: ParsedDateOperand,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct DateCheck {
    name: String,
    leaf: DateLeaf,
}

impl DateCheck {
    pub(crate) fn validity(name: String, operator: DateValidity) -> Self {
        Self {
            name,
            leaf: DateLeaf::Validity(operator),
        }
    }

    pub(crate) fn comparison(
        name: String,
        operator: Operator,
        component: DateComponent,
        operand: ParsedDateOperand,
    ) -> Self {
        Self {
            name,
            leaf: DateLeaf::Comparison {
                operator,
                component,
                operand,
            },
        }
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Whether the leaf is `is_complete_date` on `name` — the guard
    /// shape a missing `dy` target rebinds through.
    pub(crate) fn requires_complete_date(&self, name: &str) -> bool {
        self.name == name && matches!(self.leaf, DateLeaf::Validity(DateValidity::IsCompleteDate))
    }

    pub(crate) fn operand_column(&self) -> Option<&str> {
        match &self.leaf {
            DateLeaf::Comparison {
                operand: ParsedDateOperand::Column(name),
                ..
            } => Some(name),
            _ => None,
        }
    }

    /// The `$id` of a symbolic date-aggregate comparison operand —
    /// carried as a `$`-prefixed `Column` until bound.
    pub(crate) fn operation_id(&self) -> Option<&str> {
        match &self.leaf {
            DateLeaf::Comparison {
                operand: ParsedDateOperand::Column(id),
                ..
            } if id.starts_with('$') => Some(id.as_str()),
            _ => None,
        }
    }

    pub(crate) fn name_operation_id(&self) -> Option<&str> {
        self.name.starts_with('$').then_some(self.name.as_str())
    }

    pub(crate) fn operation_ids(&self) -> Vec<&str> {
        let mut ids = Vec::with_capacity(2);
        if let Some(id) = self.name_operation_id() {
            ids.push(id);
        }
        if let Some(id) = self.operation_id()
            && !ids.contains(&id)
        {
            ids.push(id);
        }
        ids
    }

    /// Binds a symbolic `$id` comparison operand to an evaluated
    /// date-aggregate result: a known `Column` id becomes the parsed
    /// literal date, or [`ParsedDateOperand::Missing`] when the
    /// aggregate found no valid value (`""`). Returns `true` when the
    /// operand was rebound — callers clone before binding so the
    /// original check stays symbolic.
    pub(crate) fn bind_date_aggregate<'a>(
        &mut self,
        text: impl FnOnce(&str) -> Option<&'a str>,
    ) -> bool {
        if let DateLeaf::Comparison { operand, .. } = &mut self.leaf
            && let ParsedDateOperand::Column(id) = operand
            && id.starts_with('$')
            && let Some(text) = text(id.as_str())
        {
            *operand = if text.is_empty() {
                ParsedDateOperand::Missing
            } else {
                ParsedDateOperand::Literal(
                    ParsedDate::parse(text).expect("a date aggregate result is a canonical date"),
                )
            };
            return true;
        }
        false
    }

    pub(crate) fn map_names<E>(
        &mut self,
        mut map: impl FnMut(String) -> Result<String, E>,
    ) -> Result<(), E> {
        self.name = map(std::mem::take(&mut self.name))?;
        if let DateLeaf::Comparison {
            operand: ParsedDateOperand::Column(name),
            ..
        } = &mut self.leaf
        {
            *name = map(std::mem::take(name))?;
        }
        Ok(())
    }

    pub(crate) fn accepts(data_type: &DataType) -> bool {
        matches!(data_type, DataType::Utf8 | DataType::LargeUtf8)
    }

    pub(crate) fn codes(
        &self,
        left: &dyn Array,
        right: Option<&dyn Array>,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        let left = StringCells::new(left, &self.name)?;
        match &self.leaf {
            DateLeaf::Validity(operator) => Ok((0..left.len())
                .map(|row| validity_outcome(*operator, left.cell(row)))
                .collect()),
            DateLeaf::Comparison {
                operator,
                component,
                operand,
            } => {
                let (right_name, right_cells, right_literal) = match operand {
                    ParsedDateOperand::Column(name) => (
                        name.as_str(),
                        Some(StringCells::new(
                            right.ok_or_else(|| EvaluationError::Backend {
                                reason: format!("date operand {name:?} has no bound column"),
                            })?,
                            name,
                        )?),
                        None,
                    ),
                    ParsedDateOperand::Literal(literal) => ("", None, Some(literal)),
                    ParsedDateOperand::Missing => ("", None, None),
                };
                let mut codes = Vec::with_capacity(left.len());
                for row in 0..left.len() {
                    let right_cell = right_cells.as_ref().and_then(|cells| cells.cell(row));
                    codes.push(compare_row(
                        *operator,
                        *component,
                        left.cell(row),
                        right_cell,
                        right_literal,
                        self.name.as_str(),
                        right_name,
                    )?);
                }
                Ok(codes)
            }
        }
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
                    .ok_or_else(|| EvaluationError::Backend {
                        reason: format!("date column {name:?} has an unexpected array type"),
                    })?,
            )),
            DataType::LargeUtf8 => Ok(Self::LargeUtf8(
                array
                    .as_any()
                    .downcast_ref::<LargeStringArray>()
                    .ok_or_else(|| EvaluationError::Backend {
                        reason: format!("date column {name:?} has an unexpected array type"),
                    })?,
            )),
            other => Err(EvaluationError::IncompatibleTypes {
                reason: format!("date column {name:?} declares unsupported type {other}"),
            }),
        }
    }

    fn len(&self) -> usize {
        match self {
            StringCells::Utf8(array) => array.len(),
            StringCells::LargeUtf8(array) => array.len(),
        }
    }

    fn cell(&self, row: usize) -> Option<&'a str> {
        match self {
            StringCells::Utf8(array) => (!array.is_null(row)).then(|| array.value(row)),
            StringCells::LargeUtf8(array) => (!array.is_null(row)).then(|| array.value(row)),
        }
    }
}

fn validity_outcome(operator: DateValidity, cell: Option<&str>) -> RowOutcome {
    let fails = match operator {
        DateValidity::InvalidDate => !cell.is_some_and(is_valid_date),
        DateValidity::InvalidDuration { negative } => {
            cell.is_some_and(|text| !is_valid_duration(text, negative))
        }
        DateValidity::InvalidDateInterval => !cell.is_some_and(is_valid_interval),
        DateValidity::IsCompleteDate => cell.is_some_and(is_complete_date),
        DateValidity::IsIncompleteDate => !cell.is_some_and(is_complete_date),
    };
    if fails {
        RowOutcome::Fail
    } else {
        RowOutcome::Pass
    }
}

#[derive(Clone)]
struct DateAnalysis {
    valid: bool,
    precision: Option<usize>,
    instant: Option<NaiveDateTime>,
}

fn compare_row(
    operator: Operator,
    component: DateComponent,
    left: Option<&str>,
    right: Option<&str>,
    literal: Option<&ParsedDate>,
    left_name: &str,
    right_name: &str,
) -> Result<RowOutcome, EvaluationError> {
    let missing = |cell: Option<&str>| cell.is_none_or(str::is_empty);
    let left_missing = missing(left);
    let right_missing = match literal {
        Some(_) => false,
        None => missing(right),
    };
    if left_missing && right_missing {
        return Ok(RowOutcome::Pass);
    }
    let left_analysis = left.map(analyze);
    let right_analysis = match literal {
        Some(literal) => Some(DateAnalysis {
            valid: true,
            precision: literal.precision,
            instant: literal.instant,
        }),
        None => right.map(analyze),
    };
    let comparable = left_analysis.as_ref().is_some_and(|a| a.valid)
        && right_analysis.as_ref().is_some_and(|a| a.valid);
    if !comparable {
        return Ok(if operator == Operator::NotEqualTo {
            RowOutcome::Fail
        } else {
            RowOutcome::Pass
        });
    }
    let left = left_analysis.expect("comparable left");
    let right = right_analysis.expect("comparable right");
    let precision = if component == DateComponent::Auto {
        let Some(precision) = left.precision.min(right.precision) else {
            return Ok(RowOutcome::Pass);
        };
        Some(precision)
    } else {
        None
    };
    let right_label = if right_name.is_empty() {
        "the literal operand"
    } else {
        right_name
    };
    let (left_instant, right_instant) = (
        left.instant.ok_or_else(|| unconvertible(left_name))?,
        right.instant.ok_or_else(|| unconvertible(right_label))?,
    );
    let (left_parts, right_parts) = (components(left_instant), components(right_instant));
    let holds = match precision {
        Some(precision) => relate(
            operator,
            left_parts[..=precision].cmp(&right_parts[..=precision]),
        ),
        None => relate(
            operator,
            left_parts[component.index()].cmp(&right_parts[component.index()]),
        ),
    };
    Ok(if holds {
        RowOutcome::Fail
    } else {
        RowOutcome::Pass
    })
}

fn unconvertible(name: &str) -> EvaluationError {
    EvaluationError::Backend {
        reason: format!(
            "date operand {name} holds a pattern-valid value that cannot be converted \
             to a comparable datetime (a calendar date in the year range 1..=9999 \
             with representable components is required)"
        ),
    }
}

fn relate(operator: Operator, ordering: Ordering) -> bool {
    match operator {
        Operator::EqualTo => ordering == Ordering::Equal,
        Operator::NotEqualTo => ordering != Ordering::Equal,
        Operator::LessThan => ordering == Ordering::Less,
        Operator::LessThanOrEqualTo => ordering != Ordering::Greater,
        Operator::GreaterThan => ordering == Ordering::Greater,
        Operator::GreaterThanOrEqualTo => ordering != Ordering::Less,
    }
}

fn components(instant: NaiveDateTime) -> [i64; COMPONENTS] {
    [
        i64::from(instant.year()),
        i64::from(instant.month()),
        i64::from(instant.day()),
        i64::from(instant.hour()),
        i64::from(instant.minute()),
        i64::from(instant.second()),
        i64::from(instant.and_utc().timestamp_subsec_micros()),
    ]
}

fn is_valid_date(text: &str) -> bool {
    if text.is_empty() || captures(text).is_none() {
        return false;
    }
    parse_strict(text).is_some() || has_uncertainty(text)
}

fn is_complete_date(text: &str) -> bool {
    parse_complete(text)
}

fn has_uncertainty(text: &str) -> bool {
    text.contains('/') || text.contains("--") || text.contains("-:")
}

fn is_valid_duration(text: &str, negative: bool) -> bool {
    let body = if negative {
        text.strip_prefix('-').unwrap_or(text)
    } else {
        text
    };
    if !body.starts_with('P') || body.len() == 1 {
        return false;
    }
    if body
        .bytes()
        .filter(|b| matches!(b, b'.' | b','))
        .nth(1)
        .is_some()
    {
        return false;
    }
    let bytes = body.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'T' && !bytes.get(index + 1).is_some_and(u8::is_ascii_digit) {
            return false;
        }
    }
    DURATION_PATTERN.is_match(body)
}

fn is_valid_interval(text: &str) -> bool {
    let Some((start, end)) = text.split_once('/') else {
        return false;
    };
    if start.is_empty() || end.is_empty() || end.contains('/') {
        return false;
    }
    let start_date = is_valid_interval_date(start);
    let end_date = is_valid_interval_date(end);
    (start_date && end_date)
        || (start_date && is_valid_duration(end, false))
        || (is_valid_duration(start, false) && end_date)
}

fn is_valid_interval_date(text: &str) -> bool {
    if text.contains("-:") {
        return false;
    }
    let Some(captures) = INTERVAL_DATE_PATTERN.captures(text) else {
        return false;
    };
    let year = captures.name("year").expect("anchored year").as_str();
    let Some(month) = captures.name("month") else {
        return true;
    };
    if captures.name("unknown_day").is_some() {
        return true;
    }
    let month: u32 = month.as_str().parse().expect("two ASCII digits");
    let Some(day) = captures.name("day") else {
        return (1..=12).contains(&month);
    };
    if year.starts_with('-') {
        return false;
    }
    let year: i32 = year.parse().expect("four ASCII digits");
    let day: u32 = day.as_str().parse().expect("two ASCII digits");
    NaiveDate::from_ymd_opt(year, month, day).is_some()
}

struct Captures<'a> {
    matches: regex::Captures<'a>,
}

fn captures(text: &str) -> Option<Captures<'_>> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    DATE_PATTERN
        .captures(text)
        .map(|matches| Captures { matches })
}

impl Captures<'_> {
    fn component(&self, index: usize) -> Option<&str> {
        let names: [&str; 3] = match index {
            YEAR => ["year", "interval_year", ""],
            MONTH => ["month", "interval_month", ""],
            DAY => ["day", "interval_day", ""],
            HOUR => ["hour", "interval_hour", "timeonly_hour"],
            MINUTE => ["minute", "interval_minute", "timeonly_minute"],
            SECOND => ["second", "interval_second", "timeonly_second"],
            _ => [
                "microsecond",
                "interval_microsecond",
                "timeonly_microsecond",
            ],
        };
        names
            .iter()
            .filter(|name| !name.is_empty())
            .find_map(|name| self.matches.name(name).map(|m| m.as_str()))
    }

    fn precision(&self) -> Option<usize> {
        for index in 0..COMPONENTS {
            if self
                .component(index)
                .is_none_or(|text| text.is_empty() || text == "-")
            {
                return (index > 0).then(|| index - 1);
            }
        }
        Some(MICROSECOND)
    }

    fn uncertain_instant(&self) -> Option<NaiveDateTime> {
        let component_int = |index: usize, default: i64| -> Option<i64> {
            let text = self.component(index).unwrap_or("-");
            if text.is_empty() || text == "-" {
                return Some(default);
            }
            text.parse::<i64>().ok()
        };
        let year = i32::try_from(component_int(YEAR, DEFAULTS[YEAR])?).ok()?;
        if !(1..=9999).contains(&year) {
            return None;
        }
        let date = NaiveDate::from_ymd_opt(
            year,
            u32::try_from(component_int(MONTH, DEFAULTS[MONTH])?).ok()?,
            u32::try_from(component_int(DAY, DEFAULTS[DAY])?).ok()?,
        )?;
        let time = NaiveTime::from_hms_micro_opt(
            u32::try_from(component_int(HOUR, DEFAULTS[HOUR])?).ok()?,
            u32::try_from(component_int(MINUTE, DEFAULTS[MINUTE])?).ok()?,
            u32::try_from(component_int(SECOND, DEFAULTS[SECOND])?).ok()?,
            u32::try_from(component_int(MICROSECOND, DEFAULTS[MICROSECOND])?).ok()?,
        )?;
        Some(NaiveDateTime::new(date, time))
    }
}

fn analyze(text: &str) -> DateAnalysis {
    let Some(captures) = captures(text) else {
        return DateAnalysis {
            valid: false,
            precision: None,
            instant: None,
        };
    };
    let precision = captures.precision();
    if let Some(strict) = parse_strict(text) {
        return DateAnalysis {
            valid: true,
            precision,
            instant: strict.instant(),
        };
    }
    if !has_uncertainty(text) {
        return DateAnalysis {
            valid: false,
            precision,
            instant: None,
        };
    }
    DateAnalysis {
        valid: true,
        precision,
        instant: captures.uncertain_instant(),
    }
}

struct StrictParse {
    naive: NaiveDateTime,
    offset_minutes: Option<i32>,
}

impl StrictParse {
    fn instant(&self) -> Option<NaiveDateTime> {
        match self.offset_minutes {
            None => Some(self.naive),
            Some(minutes) => self
                .naive
                .and_utc()
                .checked_sub_signed(chrono::Duration::minutes(i64::from(minutes)))
                .map(|instant| instant.naive_utc())
                .filter(|instant| (1..=9999).contains(&instant.year())),
        }
    }
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

fn parse_strict(text: &str) -> Option<StrictParse> {
    let (date, time) = match text.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (text, None),
    };
    parse_strict_parts(date, time, false)
}

/// The shared strict parser over an already-split date and optional
/// time: `YYYY[-MM[-DD]]` — missing month/day supply `1` — plus a
/// strict ISO time. `compact_offset` additionally admits a `±HHMM`
/// signed offset (the `dy` operand form); ordinary parsing keeps
/// `±HH:MM` only.
fn parse_strict_parts(date: &str, time: Option<&str>, compact_offset: bool) -> Option<StrictParse> {
    if !date.is_ascii() || time.is_some_and(|time| !time.is_ascii()) {
        return None;
    }
    let mut fields = date.split('-');
    let year_text = fields.next()?;
    if year_text.len() != 4 || !digits(year_text) {
        return None;
    }
    let year: i32 = year_text.parse().ok()?;
    if !(1..=9999).contains(&year) {
        return None;
    }
    let month_text = fields.next();
    let day_text = fields.next();
    if fields.next().is_some() {
        return None;
    }
    let (month, day) = match (month_text, day_text) {
        (None, None) => (1, 1),
        (Some(month), None) => (month.parse().ok()?, 1),
        (Some(month), Some(day)) => (month.parse().ok()?, day.parse().ok()?),
        _ => return None,
    };
    for field in [month_text, day_text].into_iter().flatten() {
        if field.len() != 2 || !digits(field) {
            return None;
        }
    }
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let (naive, offset_minutes) = match time {
        None => (date.and_hms_opt(0, 0, 0)?, None),
        Some(time) => {
            if month_text.is_none() || day_text.is_none() {
                return None;
            }
            let (hour, minute, second, micros, offset) = strict_time(time, compact_offset)?;
            (
                date.and_time(NaiveTime::from_hms_micro_opt(hour, minute, second, micros)?),
                offset,
            )
        }
    };
    Some(StrictParse {
        naive,
        offset_minutes,
    })
}

/// The calendar date of a complete `YYYY-MM-DD` ISO text with an
/// optional ISO time — the supplied local calendar date, never the
/// UTC-adjusted instant. Partial dates, other layouts, and invalid
/// times return `None`.
pub(crate) fn calendar_date_for_full_iso(text: &str) -> Option<NaiveDate> {
    let date_text = text.split_once('T').map_or(text, |(date, _)| date);
    (date_text.len() == 10).then_some(())?;
    Some(parse_strict(text)?.naive.date())
}

/// The `YYYY-MM-DD` prefix of `text` when it is a complete real
/// local calendar date — split at `T` or a space and validated on
/// the prefix alone, so trailing text neither helps nor hurts. A
/// borrowed `&str`: the aggregation scans select it without
/// copying, and the caller copies only the selected result.
pub(crate) fn complete_date_prefix_for_aggregation(text: &str) -> Option<&str> {
    let date = text.split_once(['T', ' ']).map_or(text, |(date, _)| date);
    if date.len() != 10 {
        return None;
    }
    calendar_date_for_full_iso(date).map(|_| date)
}

/// The `(local calendar date, date-precision)` of a `dy` operand —
/// `YYYY`, `YYYY-MM`, or `YYYY-MM-DD` optionally followed by `T` or
/// a space and a strict ISO time (whose signed offset may also be
/// compact `±HHMM`). Precision is the date text length — 4, 7, or
/// 10 — and the date is the supplied local calendar, never the
/// UTC-adjusted instant. Anything that fails strict validation —
/// an impossible date, a partial date shorter than a year, or a
/// malformed time — returns `None`.
pub(crate) fn study_day_date(text: &str) -> Option<(NaiveDate, usize)> {
    let (date, time) = match text.split_once(['T', ' ']) {
        Some((date, time)) => (date, Some(time)),
        None => (text, None),
    };
    let parsed = parse_strict_parts(date, time, true)?;
    Some((parsed.naive.date(), date.len()))
}

fn strict_time(text: &str, compact_offset: bool) -> Option<(u32, u32, u32, u32, Option<i32>)> {
    let (time, offset) = match text.find(['Z', '+', '-']) {
        Some(index) => {
            let (time, tail) = text.split_at(index);
            let offset = match &tail[..1] {
                "Z" if tail.len() == 1 => 0,
                sign => {
                    let digits_part = &tail[1..];
                    // `±HH:MM` always; a compact `±HHMM` only under
                    // the `dy` operand's relaxed offset form.
                    let (hour, minute) = digits_part.split_once(':').or_else(|| {
                        (compact_offset && digits_part.len() == 4 && digits(digits_part))
                            .then(|| digits_part.split_at(2))
                    })?;
                    if hour.len() != 2 || minute.len() != 2 || !digits(hour) || !digits(minute) {
                        return None;
                    }
                    let (hour, minute) = (hour.parse::<i32>().ok()?, minute.parse::<i32>().ok()?);
                    if hour > 23 || minute > 59 {
                        return None;
                    }
                    let minutes = hour * 60 + minute;
                    if sign == "-" { -minutes } else { minutes }
                }
            };
            (time, Some(offset))
        }
        None => (text, None),
    };
    let (time, fraction) = match time.split_once('.') {
        Some((time, fraction)) => {
            if fraction.is_empty() || !digits(fraction) {
                return None;
            }
            (time, Some(fraction))
        }
        None => (time, None),
    };
    let mut parts = time.split(':');
    let hour = parts.next()?;
    if hour.len() != 2 || !digits(hour) {
        return None;
    }
    let pair = |part: Option<&str>| -> Option<u32> {
        match part {
            None => Some(0),
            Some(text) if text.len() == 2 && digits(text) => {
                let value: u32 = text.parse().ok()?;
                (value <= 59).then_some(value)
            }
            Some(_) => None,
        }
    };
    let hour: u32 = hour.parse().ok()?;
    if hour > 23 {
        return None;
    }
    let minute = pair(parts.next())?;
    let second = pair(parts.next())?;
    if parts.next().is_some() {
        return None;
    }
    let micros = match fraction {
        None => 0,
        Some(fraction) => {
            if !time.contains(':') || time.split(':').count() != 3 {
                return None;
            }
            let mut padded = [b'0'; 6];
            for (slot, byte) in padded.iter_mut().zip(fraction.bytes()) {
                *slot = byte;
            }
            std::str::from_utf8(&padded).ok()?.parse().ok()?
        }
    };
    Some((hour, minute, second, micros, offset))
}

fn parse_complete(text: &str) -> bool {
    let Some(date_len) = complete_date_prefix(text) else {
        return false;
    };
    let rest = &text[date_len..];
    if rest.is_empty() {
        return true;
    }
    let mut chars = rest.chars();
    chars.next();
    complete_time(chars.as_str())
}

fn complete_date_prefix(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let digit_at =
        |range: std::ops::Range<usize>| -> bool { bytes[range].iter().all(u8::is_ascii_digit) };
    let year = |text: &str| -> Option<i32> {
        let year: i32 = text.parse().ok()?;
        (1..=9999).contains(&year).then_some(year)
    };
    if bytes.len() >= 10
        && digit_at(0..4)
        && bytes[4] == b'-'
        && digit_at(5..7)
        && bytes[7] == b'-'
        && digit_at(8..10)
    {
        let (Some(y), Some(m), Some(d)) = (
            year(&text[0..4]),
            text[5..7].parse::<u32>().ok(),
            text[8..10].parse::<u32>().ok(),
        ) else {
            return None;
        };
        if NaiveDate::from_ymd_opt(y, m, d).is_none() {
            return None;
        }
        return Some(10);
    }
    if bytes.len() >= 10
        && digit_at(0..4)
        && bytes[4] == b'-'
        && bytes[5] == b'W'
        && digit_at(6..8)
        && bytes[8] == b'-'
        && bytes[9].is_ascii_digit()
    {
        let weekday = match bytes[9] {
            b'1' => chrono::Weekday::Mon,
            b'2' => chrono::Weekday::Tue,
            b'3' => chrono::Weekday::Wed,
            b'4' => chrono::Weekday::Thu,
            b'5' => chrono::Weekday::Fri,
            b'6' => chrono::Weekday::Sat,
            b'7' => chrono::Weekday::Sun,
            _ => return None,
        };
        let (Some(y), Some(w)) = (year(&text[0..4]), text[6..8].parse::<u32>().ok()) else {
            return None;
        };
        let date = NaiveDate::from_isoywd_opt(y, w, weekday)?;
        if date.year() > 9999 {
            return None;
        }
        return Some(10);
    }
    if bytes.len() >= 8 && digit_at(0..8) {
        let (Some(y), Some(m), Some(d)) = (
            year(&text[0..4]),
            text[4..6].parse::<u32>().ok(),
            text[6..8].parse::<u32>().ok(),
        ) else {
            return None;
        };
        if NaiveDate::from_ymd_opt(y, m, d).is_none() {
            return None;
        }
        return Some(8);
    }
    if bytes.len() >= 8 && digit_at(0..4) && bytes[4] == b'-' && bytes[5] == b'W' && digit_at(6..8)
    {
        let (Some(y), Some(w)) = (year(&text[0..4]), text[6..8].parse::<u32>().ok()) else {
            return None;
        };
        let date = NaiveDate::from_isoywd_opt(y, w, chrono::Weekday::Mon)?;
        if date.year() > 9999 {
            return None;
        }
        return Some(8);
    }
    if bytes.len() >= 7 && digit_at(0..4) && bytes[4] == b'W' && digit_at(5..7) {
        if bytes.len() >= 8 && bytes[7].is_ascii_digit() {
            let weekday = match bytes[7] {
                b'1' => chrono::Weekday::Mon,
                b'2' => chrono::Weekday::Tue,
                b'3' => chrono::Weekday::Wed,
                b'4' => chrono::Weekday::Thu,
                b'5' => chrono::Weekday::Fri,
                b'6' => chrono::Weekday::Sat,
                b'7' => chrono::Weekday::Sun,
                _ => return None,
            };
            let (Some(y), Some(w)) = (year(&text[0..4]), text[5..7].parse::<u32>().ok()) else {
                return None;
            };
            let date = NaiveDate::from_isoywd_opt(y, w, weekday)?;
            if date.year() > 9999 {
                return None;
            }
            return Some(8);
        }
        let (Some(y), Some(w)) = (year(&text[0..4]), text[5..7].parse::<u32>().ok()) else {
            return None;
        };
        let date = NaiveDate::from_isoywd_opt(y, w, chrono::Weekday::Mon)?;
        if date.year() > 9999 {
            return None;
        }
        return Some(7);
    }
    None
}

fn hm_parts(body: &str) -> Option<[u32; 3]> {
    let pair = |text: &str, index: usize| -> Option<u32> {
        let part = &text[index * 2..index * 2 + 2];
        digits(part).then(|| part.parse().ok())?
    };
    match body.len() {
        2 | 4 | 6 if digits(body) => Some([
            pair(body, 0)?,
            if body.len() >= 4 { pair(body, 1)? } else { 0 },
            if body.len() == 6 { pair(body, 2)? } else { 0 },
        ]),
        5 | 8 => {
            let expected = if body.len() == 5 { 2 } else { 3 };
            let parts: Vec<&str> = body.split(':').collect();
            if parts.len() != expected || parts.iter().any(|part| part.len() != 2 || !digits(part))
            {
                return None;
            }
            Some([
                parts[0].parse().ok()?,
                parts[1].parse().ok()?,
                if expected == 3 {
                    parts[2].parse().ok()?
                } else {
                    0
                },
            ])
        }
        _ => None,
    }
}

fn complete_time(text: &str) -> bool {
    if text.is_empty() || !text.is_ascii() {
        return false;
    }
    let (body, offset) = match text.find(['Z', '+', '-']) {
        Some(index) => {
            let (body, tail) = text.split_at(index);
            if tail == "Z" {
                (body, None)
            } else if tail.starts_with('+') || tail.starts_with('-') {
                (body, Some(&tail[1..]))
            } else {
                return false;
            }
        }
        None => (text, None),
    };
    let (hm, _fraction) = match body.split_once(['.', ',']) {
        Some((hm, fraction)) => {
            if !digits(fraction) {
                return false;
            }
            (hm, true)
        }
        None => (body, false),
    };
    let Some([hour, minute, second]) = hm_parts(hm) else {
        return false;
    };
    if hour > 23 || minute > 59 || second > 59 {
        return false;
    }
    match offset {
        None => true,
        Some(offset) => {
            let (offset_hm, offset_fraction) = match offset.split_once(['.', ',']) {
                Some((hm, fraction)) => (hm, Some(fraction)),
                None => (offset, None),
            };
            if let Some(fraction) = offset_fraction {
                if !digits(fraction) {
                    return false;
                }
            }
            hm_parts(offset_hm)
                .map(|[h, m, s]| h * 3600 + m * 60 + s < 86400)
                .unwrap_or(false)
        }
    }
}

#[cfg(test)]
#[path = "date_tests.rs"]
mod tests;

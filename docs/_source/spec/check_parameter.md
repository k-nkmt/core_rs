# Check parameters

> Check parameters are configuration elements that define how validation rules are applied within the CDISC rules engine. These parameters control the behavior, scope, and criteria for data validation checks across clinical trial datasets. Each parameter serves a specific purpose in customizing rule logic to ensure data integrity and compliance with CDISC standards.
>
> The rules engine uses these parameters to construct validation logic that can be applied to various datasets to identify data inconsistencies, missing values, invalid formats, and other quality issues.

**Engine behavior:** recognized but unsupported parameter combinations report `unsupported`; malformed values cause a definition error.

## name

> Identifies the specific variable or field name that the validation rule targets. This parameter links the rule to the appropriate data element within the dataset.

**Engine behavior:** the target column name; a leading `--` expands against the target dataset domain where the operator supports this syntax.

## operator

> Defines the specific validation operation to be performed. This parameter determines the type of check the engine will execute (e.g., equal_to, not_null, within_range, invalid_duration).

**Engine behavior:** see the [Check operators](check_operator/index.md) for supported names. Recognized but unsupported names report `unsupported`; unknown names cause a definition error.

## prefix

> Specifies a string prefix that should be present at the beginning of a variable's value. Used for format validation and standardization checks.

**Engine behavior:** `prefix` is a width measured in Unicode scalar values. The regex forms accept zero for an empty prefix in YAML, while the fixed-affix comparison and membership forms require a positive integer.

See the [`prefix_matches_regex` example](check_operator/string.md#prefix_matches_regex).

## suffix

> Specifies a string suffix that should be present at the end of a variable's value. Complements prefix validation for comprehensive format checking.

**Engine behavior:** `suffix` is a width measured in Unicode scalar values from the end of the cell. The regex forms accept zero for an empty suffix in YAML, while the fixed-affix comparison and membership forms require a positive integer.

See the [`suffix_matches_regex` example](check_operator/string.md#suffix_matches_regex).

## separator

> Specifies the delimiter character(s) used to split string values into parts for comparison. Used by operators that validate paired data formats to ensure both parts have equal precision or completeness. Default value is "/" (forward slash) if not specified.

See [`split_parts_have_equal_length`](check_operator/string.md#split_parts_have_equal_length) and [`split_parts_have_unequal_length`](check_operator/string.md#split_parts_have_unequal_length).

## regex

> Specifies a regular expression pattern used to extract portions of string values before performing validation operations.

**Engine behavior:** `regex` is adopted for `does_not_equal_string_part`, `equals_string_part`, `target_is_sorted_by`, and `target_is_not_sorted_by`. For the string-part operators, the first capture group, or the whole match when there is no group, is the extracted part.

See the [`does_not_equal_string_part` example](check_operator/string.md#does_not_equal_string_part).

## value

> Contains the reference value or criteria against which the validation check is performed. The interpretation of this parameter depends on the `value_is_literal` setting.

**Engine behavior:** operand interpretation is operator-specific: comparison operators distinguish literal, column, and operation-reference operands, while grouping operators read `value` as column names or thresholds. See the operator pages for the adopted forms.

## value_is_literal

> Boolean parameter that signifies whether the string in the value key should be treated as a literal string. When value_is_literal is false or not specified, the string in the value key will be interpreted as a variable name in the dataset.
>
> > IDVAR = "VISIT" as a value, not IDVAR = VISIT as a variable in the dataset
>
> ```yaml
> - "name": "IDVAR"
>   "operator": "equal_to"
>   "value": "VISIT"
>   "value_is_literal": true
> ```

**Engine behavior:** `true` marks `value` as fixed text where an operator adopts the flag. When omitted, relational comparison text resolves as a column reference, while several fixed-string operators already treat their operand as literal.

### Example: `value_is_literal: true`

```{case} parameters.value_is_literal.value_is_literal_true
```

### Example: `value_is_literal` omitted

```{case} parameters.value_is_literal.value_is_literal_omitted
```

## type_insensitive

> Controls how values of different types are compared: `true` converts both values to strings before comparison, while `numeric` compares values numerically when both can be converted to numbers.

**Engine behavior:** adopted on the equality comparisons (`equal_to`, `not_equal_to`), the ordering comparisons (`less_than`, `less_than_or_equal_to`, `greater_than`, `greater_than_or_equal_to`), and the string-part operators (`equals_string_part`, `does_not_equal_string_part`). `true` converts both operands to their string representation — byte-exact for equality, lexicographic for ordering — while `numeric` compares through the exact decimal cast. Null, empty, `NaN`, and — for ordering — values that cannot be converted pass. On any other operator the parameter is `unsupported` or a definition error.

See the [`less_than` example with `type_insensitive: numeric`](check_operator/relational.md#less_than).

## within

> Specifies the column name used for grouping data before applying validation rules. In the rules engine implementation, this parameter is processed through `replace_prefix()` and used in `groupby()` operations to ensure validation logic is applied within appropriate data boundaries (e.g., by subject, by study).
>
> Example usage:
>
> ```yaml
> within: "USUBJID" # Group by subject ID to keep validations within subject data
> ```
>
> This parameter is essential for maintaining data integrity boundaries and preventing inappropriate cross-subject or cross-study comparisons.

**Engine behavior:** `within` is adopted by the two row-count operators, `has_next_corresponding_record`, `does_not_have_next_corresponding_record`, `target_is_sorted_by`, and `target_is_not_sorted_by`; on other checks, including `empty_within_except_last_row` and `non_empty_within_except_last_row`, it remains `unsupported`.

## ordering

> Specifies the column name used to sort data before applying validation rules. In the rules engine, this parameter is processed through `replace_prefix()` and used in `sort_values()` operations to establish the correct sequence for row-by-row comparisons. Critical for operators that depend on data order, such as `has_next_corresponding_record`.
>
> Example usage:
>
> ```yaml
> ordering: "VISITNUM" # Sort by visit number to ensure proper sequence
> ```

**Engine behavior:** `ordering` is adopted only by the adjacent-row operators: required for `has_next_corresponding_record` / `does_not_have_next_corresponding_record` and optional for `empty_within_except_last_row` / `non_empty_within_except_last_row`.

## Operation parameters

### id

> String identifier for the operation result. Used to reference operation outputs in subsequent rule logic.

**Engine behavior:** the `$`-prefixed identifier is unique within a rule and lets checks reference an operation result.

### domain

> Specifies the domain or data structure context for the operation. References Dataset or DataStructure definitions.

**Engine behavior:** operations that read a table accept a submitted domain or named reference table; omitting `domain` reads the evaluation target.

### filter

> Dictionary containing filter criteria for conditional validation. When specified, operations work only on data subsets that meet the filter criteria.
>
> ```yaml
> filter:
>   AESEV: "SEVERE" # Only process severe adverse events
>   AEOUT: "FATAL" # Only process fatal outcomes
> ```

**Engine behavior:** entries are string matches combined with AND. Rule filters on operations such as `record_count` adopt the upstream trailing `&` prefix match, while non-string filter values and trailing `%` are not adopted.

**Example**

```{case} parameters.filter
```

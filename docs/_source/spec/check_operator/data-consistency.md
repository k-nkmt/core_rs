# Data Consistency operators

> Checking for consistent values across groups and validating that variables maintain uniform values within specified grouping criteria.

**Engine behavior:** these checks compare cells across the whole table. The multiple-reference forms (`value_has_multiple_references` and `value_does_not_have_multiple_references`) as well as `$` references, `regex`, `value_is_literal`, `within`, `Match Datasets`, and `Operations` combinations are not adopted for these leaves.

## is_inconsistent_across_dataset

> Checks if a variable maintains consistent values within groups defined by one or more grouping variables. Groups records by the specified value(s) and validates that the target variable has the same value within each unique combination of grouping variables. If the target has more than one distinct value within a group, all records in that group are flagged. Null values in the target count as a distinct value.
>
> Single grouping variable - true if the values of BGSTRESU differ within USUBJID:
>
> ```yaml
> - name: "BGSTRESU"
>   operator: is_inconsistent_across_dataset
>   value: "USUBJID"
> ```
>
> Multiple grouping variables - true if the values of --STRESU differ within each combination of --TESTCD, --CAT, --SCAT, --SPEC, and --METHOD:
>
> ```yaml
> - name: "--STRESU"
>   operator: is_inconsistent_across_dataset
>   value:
>     - "--TESTCD"
>     - "--CAT"
>     - "--SCAT"
>     - "--SPEC"
>     - "--METHOD"
> ```

### where_populated / where_populated_columns

> By default, every record takes part in the check, so a null target or grouping value can make an otherwise consistent group look inconsistent. These optional parameters restrict the check to records where certain variables are populated (not null and not empty). Records that are filtered out are never flagged and do not count towards a group's values.
>
> - `where_populated` (boolean): when `true`, only records where the target and all grouping variables are populated are evaluated.
> - `where_populated_columns` (list of variable names): only records where every listed variable is populated are evaluated. Use this to filter on variables that are not part of the check itself, or to filter on a specific subset instead of everything `where_populated: true` includes.
> - Both can be used together; the record must satisfy both.
> - Listed variables that do not exist in the dataset are ignored. If none of the `where_populated_columns` exist and `where_populated` is not `true`, the check raises an error.
>
> True if --ELTM differs within DOMAIN, VISITNUM, --TPTREF, and --TPTNUM, considering only records where --TPT, --TPTNUM, and --ELTM are populated:
>
> ```yaml
> - name: --ELTM
>   operator: is_inconsistent_across_dataset
>   value:
>     - DOMAIN
>     - VISITNUM
>     - --TPTREF
>     - --TPTNUM
>   where_populated_columns:
>     - --TPT
>     - --TPTNUM
>     - --ELTM
> ```

**Engine behavior:** filtered-out records are never flagged. The upstream `regex` option is unsupported.

**Example**

```{case} consistency.is_inconsistent_across_dataset
```

## has_same_values

> True if all values in `name` are the same
>
> > Condition: MHCAT ^= null
> > Rule: MHCAT ^= the same value for all records
>
> ```yaml
> Check:
>   all:
>     - name: MHCAT
>       operator: non_empty
>     - name: MHCAT
>       operator: has_same_values
> ```

**Engine behavior:** `has_same_values` checks whether one column holds a single value across the dataset; it takes no `value` operand.

**Example**

```{case} consistency.has_same_values
```

## has_different_values

> Complement of `has_same_values` — true if the values in `name` are not all the same

**Example**

```{case} consistency.has_different_values
```

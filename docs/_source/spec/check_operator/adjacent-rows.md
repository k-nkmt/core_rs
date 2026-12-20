# Adjacent row operators

> Operations involving data ordering, sequential record relationships, and validating proper sorting within groups or across entire datasets.

**Engine behavior:** group operands are column names, missing columns make rows indeterminate (`skip`), and unsupported declared types are `incomplete`.

## does_not_have_next_corresponding_record

> Complement of `has_next_corresponding_record`

**Example**

```{case} adjacent_rows.next_corresponding_record
```

## has_next_corresponding_record

> True if the current row's `name` cell equals the next row's `value` cell within the `within` group sorted by `ordering`

**Example**

```{case} adjacent_rows.has_next_corresponding_record
```

## empty_within_except_last_row

> > SEENDTC is not empty when it is not the last record, grouped by USUBJID, sorted by SESTDTC
>
> ```yaml
> - name: SEENDTC
>   operator: empty_within_except_last_row
>   ordering: SESTDTC
>   value: USUBJID
> ```

**Example**

```{case} adjacent_rows.empty_within_except_last_row
```

## non_empty_within_except_last_row

> Complement of `empty_within_except_last_row` — true when a non-final row's `name` cell is present and non-empty

**Example**

```{case} adjacent_rows.non_empty_within_except_last_row
```

## is_ordered_set

> True if the dataset rows are in ascending order of the values within `name`, grouped by the values within `value`. Value can either be a single column or multiple.
>
> ```yaml
> Check:
>   all:
>     - name: --SEQ
>       operator: is_ordered_set
>       value: USUBJID
> ```
>
> ```yaml
> Check:
>   all:
>     - name: --SEQ
>       operator: is_ordered_set
>       value:
>         - USUBJID
>         - "--TESTCD"
> ```

**Example**

```{case} ordering.is_ordered_set
```

## is_ordered_by

> True if the dataset rows are in ascending order of the values within `name` across the whole table — the ungrouped form taking an `order` of `asc` or `dsc`
>
> ```yaml
> Check:
>   all:
>     - name: --SEQ
>       operator: is_ordered_by
>       order: asc
> ```

**Example**

```{case} ordering.is_ordered_by
```

## is_not_ordered_by

> Complement of `is_ordered_by`

**Example**

```{case} ordering.is_not_ordered_by
```

## is_not_ordered_set

**Example**

```{case} ordering.is_not_ordered_set
```

## target_is_sorted_by

> True if the values in name are ordered according to the values specified by value
> in ascending/descending order, grouped by the values in within. Each value entry
> requires a variable name, a sort_order of asc or desc, and an optional
> null_position of first or last (defaults to last) which controls where null/empty
> comparator values are placed in the expected ordering. Within accepts either a
> single column or an ordered list of columns. Columns can be either number or Char
> Dates in ISO8601 YYYY-MM-DD format. Date value(s) with different precisions that
> overlap (e.g. 2005-10, 2005-10-3 and 2005-10-08) are all flagged as not sorted as
> their order cannot be inferred.
>
> Optionally supports a `regex` parameter that extracts a portion of the target
> value for sorting. The regex must contain at least one capturing group. The first
> captured group is extracted and converted to numeric if possible, allowing proper
> sorting of sequence numbers (e.g., "MIDS1", "MIDS2", ..., "MIDS10" with regex
> `.*?(\\d+)$`). This is particularly useful for variables that end with sequence
> numbers that may or may not be zero-padded.
>
> Optionally supports a `strict_incremental_ordering` parameter (defaults to false).
> When true, the target must be a strict 1, 2, 3, ... sequence within each group
> when rows are ordered by all value entries in turn, each using its own sort_order
> and null_position. Each row's target must equal its 1-based position in that
> order, so gaps, duplicates, or a sequence that does not start at 1 are flagged.
> Zero padding is ignored ("01" counts as 1), and `regex` can be combined with it to
> extract the number first. Rows with a null target are not flagged. In this mode
> the overlapping partial date check described above is not applied, and rows with
> a null comparator are placed according to null_position rather than flagged.
>
> ```yaml
> Check:
>   all:
>     - name: --SEQ
>       within:
>         - USUBJID
>         - MIDSTYPE
>       operator: target_is_sorted_by
>       value:
>         - name: --STDTC
>           sort_order: asc
>           null_position: last
> ```
>
> Example with regex for extracting sequence numbers:
>
> ```yaml
> Check:
>   all:
>     - name: MIDS
>       operator: target_is_sorted_by
>       regex: ".*?(\\d+)$" # Extract trailing digits, convert to numeric
>       value:
>         - name: SMSTDTC
>           sort_order: asc
>       within:
>         - USUBJID
>         - MIDSTYPE
> ```
>
> Example with strict incremental ordering:
>
> ```yaml
> Check:
>   all:
>     - name: --SEQ
>       operator: target_is_sorted_by
>       strict_incremental_ordering: true
>       value:
>         - name: --STDTC
>           sort_order: asc
>           null_position: last
>       within: USUBJID
> ```

**Examples**

```{case} ordering.target_is_sorted_by_non_strict
```

```{case} ordering.target_is_sorted_by
```

## target_is_not_sorted_by

> Complement of `target_is_sorted_by`

**Examples**

```{case} ordering.target_is_not_sorted_by_non_strict
```

```{case} ordering.strict_sequence
```

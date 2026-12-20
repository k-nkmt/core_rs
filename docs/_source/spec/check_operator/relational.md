# Relational operators

> Basic value comparisons and presence checks for evaluating equality, inequality, ranges, and whether values exist or are empty.

**Engine behavior:** equality and ordering comparisons support `type_insensitive` as described below. `value_is_reference: true` is supported for the [`Child` match](../match_datasets.md#child-to-parent-merge-child-true) form `IDVARVAL not_equal_to IDVAR` with `type_insensitive: true`. General dynamic column references are unsupported. `round_values` is described in the upstream guide but is absent from the adopted schema's declared properties and is currently rejected as `invalid_definition`. The case-insensitive equality operators do not support these optional parameters or `type_insensitive`.

## equal_to

> Value comparison. Works for both string and number.
> Has optional parameter:
>
> - 'value_is_reference' when true, the value parameter specifies a column name whose content determines which column to compare against dynamically.
> - 'type_insensitive' controls how values of different types are compared:
>   - `true`: both values are converted to strings before comparison. NOTE: all trailing zeroes will be removed in both strings and floats.
>   - `numeric`: when both values can be converted to numbers they are compared numerically, so `"5.0"`, `"5"` and `5` are equal. If either value can't be converted, the values are compared as strings.
> - 'round_values' when true, both the target and value will be rounded to the nearest integer
>
> > --OCCUR = N
>
> ```yaml
> - name: --OCCUR
>   operator: equal_to
>   value: "N"
> ```
>
> > IDVARVAL = the column specified in the IDVAR column for each row (type insensitive comparison).
>
> ```yaml
> - name: IDVARVAL
>   operator: equal_to
>   value: "IDVAR"
>   value_is_reference: true
>   type_insensitive: true
> ```
>
> > --STRESC = --STRESN, compared numerically
>
> ```yaml
> - name: --STRESC
>   operator: equal_to
>   type_insensitive: numeric
>   value: --STRESN
> ```
>
> > EXDOSE EQ 0
>
> ```yaml
> - name: EXDOSE
>   operator: equal_to
>   value: 0
> ```

**Example**

```{case} operators.equal_to
```

## not_equal_to

> Complement of `equal_to`. Also has the optional parameters 'value_is_reference', 'round_values' and 'type_insensitive'.
>
> > --OCCUR ^= Y
>
> ```yaml
> - name: --OCCUR
>   operator: not_equal_to
>   value: "Y"
> ```

**Example**

```{case} operators.not_equal_to
```


## equal_to_case_insensitive

> Case insensitive `equal_to`. Also has the optional parameters 'value_is_reference', 'round_values' and 'type_insensitive'.
>
> > DSTERM is "Informed consent obtained"
>
> ```yaml
> - name: DSTERM
>   operator: equal_to_case_insensitive
>   value: Informed consent obtained
> ```

**Engine behavior:** `value` names a column unless `value_is_literal: true` is set.

**Example**

```{case} operators.equal_to_case_insensitive
```

## not_equal_to_case_insensitive

> Complement of `equal_to_case_insensitive`. Also has the optional parameters 'value_is_reference', 'round_values' and 'type_insensitive'.

**Engine behavior:** `value` follows the same interpretation as [`equal_to_case_insensitive`](#equal_to_case_insensitive).

**Example**

```{case} operators.not_equal_to_case_insensitive
```

## greater_than

> Value comparison
>
> > TSVAL > 0
>
> ```yaml
> - name: TSVAL
>   operator: greater_than
>   value: 0
> ```

**Example**

```{case} operators.greater_than
```

## greater_than_or_equal_to

> Value comparison
>
> > TSVAL >= 0
>
> ```yaml
> - name: TSVAL
>   operator: greater_than_or_equal_to
>   value: 1
> ```

**Example**

```{case} operators.greater_than_or_equal_to
```

## less_than

> Value comparison
>
> > TSVAL < 1
>
> ```yaml
> - name: TSVAL
>   operator: less_than
>   value: 1
> ```

**Engine behavior:** for the four ordering operators, `type_insensitive: true` compares the text representations lexicographically. `type_insensitive: numeric` compares numerically, so `"10"` exceeds `"2"`. Null, empty, `NaN`, and values that cannot be converted pass.

**Example**

```{case} operators.less_than
```

### Example: `type_insensitive: numeric`

```{case} operators.less_than_type_insensitive_numeric
```

## less_than_or_equal_to

> Value comparison
>
> > TSVAL <= 1
>
> ```yaml
> - name: TSVAL
>   operator: less_than_or_equal_to
>   value: 1
> ```

**Example**

```{case} operators.less_than_or_equal_to
```

## empty

> Value presence
>
> > --OCCUR = null
>
> ```yaml
> - name: --OCCUR
>   operator: empty
> ```

**Example**

```{case} operators.empty
```

## non_empty

> Complement of `empty`
>
> > --OCCUR ^= null
>
> ```yaml
> - name: --OCCUR
>   operator: non_empty
> ```

**Example**

```{case} operators.non_empty
```

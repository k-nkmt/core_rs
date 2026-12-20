# Data Uniqueness & Integrity operators

> Ensuring data uniqueness constraints and validating relationship integrity, including unique key combinations and one-to-one relationships between variables.

**Engine behavior:** these checks compare values across the whole table rather than row by row. Missing inputs make rows indeterminate (`skip`), and present columns with unsupported declared types are `incomplete`.

## is_unique_set

> True if the `(name, value...)` tuple is unique within the table — the positive complement of `is_not_unique_set`, so rows whose tuple repeats pass and singleton rows fail.
>
> ```yaml
> - name: "--SEQ"
>   operator: is_unique_set
>   value:
>     - "DOMAIN"
>     - "USUBJID"
>     - "--TESTCD"
> ```

**Example**

```{case} uniqueness.is_unique_set
```

## is_not_unique_set

> Complement of `is_unique_set`.
>
> > --SEQ is not unique within DOMAIN, USUBJID, and --TESTCD
>
> ```yaml
> - name: "--SEQ"
>   operator: is_not_unique_set
>   value:
>     - "DOMAIN"
>     - "USUBJID"
>     - "--TESTCD"
> ```
>
> > `name` can be a variable containing a list of columns and `value` does not need to be present
>
> ```yaml
> Rule Type: Dataset Contents Check against Define XML
> Check:
>   all:
>     - name: define_dataset_key_sequence # contains list of dataset key columns
>       operator: is_not_unique_set
> ```

**Example**

```{case} uniqueness.is_not_unique_set
```

## is_unique_relationship

> True if the mapping between `name` and the `value` column tuple is one-to-one — the positive complement of `is_not_unique_relationship`, so rows involved in a cardinality conflict pass and conflict-free rows fail.

**Example**

```{case} uniqueness.is_unique_relationship
```

## is_not_unique_relationship

> Complement of `is_unique_relationship`

**Example**

```{case} uniqueness.is_not_unique_relationship
```

## present_on_multiple_rows_within

> True if the same value of `name` is present on multiple rows, grouped by `within`. A maximum allowed number of occurrences can be specified in the value attribute. In this instance the value: 4 means that an error will be flagged if the same value appears more than 4 times within a USUBJID. By default the operator will flag any time a value appears more than once.
>
> ```yaml
> - operator: "present_on_multiple_rows_within"
>   name: "RELID"
>   value: 4 (optional)
>   within: "USUBJID"
> ```

**Example**

```{case} uniqueness.present_on_multiple_rows_within
```

## not_present_on_multiple_rows_within

> Complement of `present_on_multiple_rows_within`
>
> ```yaml
> - operator: "not_present_on_multiple_rows_within"
>   name: "RELID"
>   value: 4 (optional)
>   within: "USUBJID"
> ```

**Example**

```{case} uniqueness.not_present_on_multiple_rows_within
```

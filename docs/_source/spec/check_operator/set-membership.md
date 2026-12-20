# Set Membership operators

> Testing whether individual values or string parts belong to specific lists or sets, with support for case-sensitive and case-insensitive comparisons.

**Engine behavior:** `contains_all` and `not_contains_all` compare distinct non-empty text values against a non-empty literal list. The `shares_*` and `is_*_ordered_subset_of` operators accept either a literal list or a column name whose whole column is read. For these seven operators, `$` references are unsupported and one whole-table verdict applies to every row.

## is_contained_by

> Value in `name` compared against a list in `value`. The list can have literal values or be a reference to a `$variable`.
>
> This operator behaves similarly to `contains`. The key distinction: `contains` checks if comparator ∈ target, while `is_contained_by` checks if target ∈ comparator.
>
> > ACTARM in ('Screen Failure', 'Not Assigned', 'Not Treated', 'Unplanned Treatment')
>
> ```yaml
> - name: "ACTARM"
>   operator: "is_contained_by"
>   value:
>     - "Screen Failure"
>     - "Not Assigned"
>     - "Not Treated"
>     - "Unplanned Treatment"
> ```

**Example**

```{case} membership.is_contained_by.is_contained_by
```

## is_not_contained_by

> Complement of `is_contained_by`
>
> > ARM not in ('Screen Failure', 'Not Assigned')
>
> ```yaml
> - name: "ARM"
>   operator: "is_not_contained_by"
>   value:
>     - "Screen Failure"
>     - "Not Assigned"
> ```

**Example**

```{case} membership.is_not_contained_by
```

## is_contained_by_case_insensitive

> Value in `name` case insensitive compared against a list in `value`. The list can have literal values or be a reference to a `$variable`.
>
> > ACTARM in ('Screen Failure', 'Not Assigned', 'Not Treated', 'Unplanned Treatment')
>
> ```yaml
> - name: "ACTARM"
>   operator: "is_contained_by_case_insensitive"
>   value:
>     - "Screen Failure"
>     - "Not Assigned"
>     - "Not Treated"
>     - "Unplanned Treatment"
> ```

**Example**

```{case} membership.is_contained_by_case_insensitive
```

## is_not_contained_by_case_insensitive

> Complement of `is_contained_by_case_insensitive`
>
> > ARM not in ('Screen Failure', 'Not Assigned')
>
> ```yaml
> - name: "ARM"
>   operator: "is_not_contained_by_case_insensitive"
>   value:
>     - "Screen Failure"
>     - "Not Assigned"
> ```

**Example**

```{case} membership.is_not_contained_by_case_insensitive
```

## prefix_is_contained_by

> Value of the first `prefix` characters of `name` compared against a list in `value`. The list can have literal values or be a reference to a `$variable`.
>
> > First 2 characters of a variable name are 'XX'
>
> ```yaml
> - name: variable_name
>   operator: prefix_is_contained_by
>   prefix: 2
>   value: [XX]
> ```

**Example**

```{case} membership.prefix_is_contained_by
```

## prefix_is_contained_by_case_insensitive

> Value of the first `prefix` characters of `name` compared case insensitively against a list in `value`. The list can have literal values or be a reference to a `$variable`.
>
> > First 2 characters of a split dataset name are a domain present in the study (any case)
>
> ```yaml
> - name: dataset_name
>   operator: prefix_is_contained_by_case_insensitive
>   prefix: 2
>   value: $list_dataset_names
> ```

**Example**

```{case} membership.prefix_is_contained_by_case_insensitive
```

## prefix_is_not_contained_by

> Complement of `prefix_is_contained_by`

**Example**

```{case} membership.prefix_is_not_contained_by
```

## prefix_is_not_contained_by_case_insensitive

> Complement of `prefix_is_contained_by_case_insensitive`
>
> > First 2 characters of a split dataset name are not a domain present in the study
>
> ```yaml
> - name: dataset_name
>   operator: prefix_is_not_contained_by_case_insensitive
>   prefix: 2
>   value: $list_dataset_names
> ```

**Example**

```{case} membership.prefix_is_not_contained_by_case_insensitive
```

## suffix_is_contained_by

> Value of the last `suffix` characters of `name` compared against a list in `value`. The list can have literal values or be a reference to a `$variable`.
>
> > Last 2 characters of DOMAIN are 'DM'
>
> ```yaml
> - name: DOMAIN
>   operator: suffix_is_contained_by
>   suffix: 2
>   value: [DM]
> ```

**Example**

```{case} membership.suffix_is_contained_by
```

## suffix_is_contained_by_case_insensitive

> Value of the last `suffix` characters of `name` compared case insensitively against a list in `value`. The list can have literal values or be a reference to a `$variable`.
>
> > Supp's parent domain (any case) exists in the study
>
> ```yaml
> - name: dataset_name
>   operator: suffix_is_contained_by_case_insensitive
>   suffix: 2
>   value: $study_domains
> ```

**Example**

```{case} membership.suffix_is_contained_by_case_insensitive
```

## suffix_is_not_contained_by

> Complement of `suffix_is_contained_by`

**Example**

```{case} membership.suffix_is_not_contained_by
```

## suffix_is_not_contained_by_case_insensitive

> Complement of `suffix_is_contained_by_case_insensitive`
>
> > Supp's parent domain (any case) does not exist in the study
>
> ```yaml
> - name: dataset_name
>   operator: suffix_is_not_contained_by_case_insensitive
>   suffix: 2
>   value: $study_domains
> ```

**Example**

```{case} membership.suffix_is_not_contained_by_case_insensitive
```

## contains_all

> True if the values in `name` contain every element of the list in `value`
>
> > All of ('Screen Failure', 'Not Assigned', 'Not Treated', 'Unplanned Treatment') in ACTARM
>
> ```yaml
> - name: "ACTARM"
>   operator: "contains_all"
>   value:
>     - "Screen Failure"
>     - "Not Assigned"
>     - "Not Treated"
>     - "Unplanned Treatment"
> ```

**Example**

```{case} membership.contains_all
```

## not_contains_all

> Complement of `contains_all`
>
> > All of ('Screen Failure', 'Not Assigned', 'Not Treated', 'Unplanned Treatment') not in ACTARM
>
> ```yaml
> - name: "ACTARM"
>   operator: "not_contains_all"
>   value:
>     - "Screen Failure"
>     - "Not Assigned"
>     - "Not Treated"
>     - "Unplanned Treatment"
> ```
>
> The operator also supports lists:
>
> ```yaml
> - name: "$spec_codelist"
>   operator: "not_contains_all"
>   value: "$ppspec_value"
> ```
>
> Where:
>
> | $spec_codelist              |   $ppspec_value    |
> | :-------------------------- | :----------------: |
> | ["CODE1", "CODE2", "CODE3"] | ["CODE1", "CODE2"] |
> | ["CODE1", "CODE2", "CODE3"] | ["CODE2", "CODE3"] |
> | ["CODE1", "CODE2", "CODE3"] |     ["CODE1"]      |

**Example**

```{case} membership.not_contains_all
```

## shares_at_least_one_element_with

> Will raise an issue if the values in `name` share at least one of the values in `value`

**Example**

```{case} membership.shares_at_least_one_element_with
```

## shares_exactly_one_element_with

> Will raise an issue if the values in `name` share exactly one distinct value with `value`

**Example**

```{case} membership.shares_exactly_one_element_with
```

## shares_no_elements_with

> Will raise an issue if the values in `name` do not share any of the values in `value`
>
> > Check if $dataset_variables shares no elements with $timing_variables
>
> ```yaml
> Rule Type: Dataset Metadata Check # One record per dataset
> Check:
>   - all:
>       name: $dataset_variables
>       operator: shares_no_elements_with
>       value: $timing_variables
> ```

**Example**

```{case} membership.shares_no_elements_with
```

## is_ordered_subset_of

> True if the values in `name`, in input order, form an ordered subset of the sequence in `value`

**Example**

```{case} membership.is_ordered_subset_of
```

## is_not_ordered_subset_of

> Complement of `is_ordered_subset_of`

**Example**

```{case} membership.is_not_ordered_subset_of
```

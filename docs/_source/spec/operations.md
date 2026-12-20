# Operations

Operations compute named results for Checks, other operations, and output columns. Each consumer must accept the operation's result type and granularity. Unsupported combinations report `unsupported`.

## Missing scan inputs

An operation whose required scan columns or source dataset are absent is indeterminate, and consuming leaves skip.
This differs from an empty but present input, which can truthfully produce `0`, an empty list, or null.
Indeterminacy propagates through dependent operations; an output reference projects the shared `Not in dataset` sentinel.
The standalone `Operations` API raises an exception when required input is missing. See its [API reference](../api/operations.md).

## record_count

> If no filter or group is provided, returns the number of records in the dataset. If filter is provided, returns the number of records in the dataset that contain the value(s) in the corresponding column(s) provided in the filter. Filter can have a wildcard `&` that when added to the end of the filter value will look for all instances of that prefix (see 4th example below). If group is provided, returns the number of rows matching each unique set of the grouping variables. These can be static column name(s) or can be derived from other operations like get_dataset_filtered_variables.
>
> If both filter and group are provided, returns the number of records in the dataset that contain the value(s) in the corresponding column(s) provided in the filter that also match each unique set of the grouping variables.
>
> **Wildcard Filtering:** Filter values ending with & will match any records where the column value starts with the specified prefix. For example, RACE& will match RACE1, RACE2, RACE3, etc. This is useful for matching related variables with numeric or alphabetic suffixes.
>
> **Regex Transformation:** If regex is provided along with group, the regex pattern will be applied to transform grouping column values before grouping. The regex is only applied to columns where the pattern matches the data type. For example, using regex `^\d{4}-\d{2}-\d{2}` on a column containing `2022-01-14T08:00` will extract `2022-01-14` for grouping purposes.
>
> If group is provided, group_aliases may also be provided to assign new grouping variable names so that results grouped by the values in one set of grouping variables can be merged onto a dataset according to the same grouping value(s) stored in different set of grouping variables. When both group and group_aliases are provided, columns are renamed according to corresponding list position (i.e., the 1st column in group is renamed to the 1st column in group_aliases, etc.). If there are more columns listed in group than in group_aliases, only the group columns with corresponding group_aliases columns will be renamed. If there are more columns listed in group_aliases than in group, the extra column names in group_aliases will be ignored.
>
> Example: return the number of records in a dataset.
>
> ```yaml
> - operator: record_count
>   id: $records_in_dataset
> ```
>
> Example: return the number of records where STUDYID = "CDISC01" and FLAGVAR = "Y".
>
> ```yaml
> - operator: record_count
>   id: $flagged_cdisc01_records_in_dataset
>   filter:
>     STUDYID: "CDISC01"
>     FLAGVAR: "Y"
> ```
>
> Example: return the number of records grouped by USUBJID and timing variables, extracting only the date portion from datetime values.
>
> ```yaml
> - operator: record_count
>   id: $records_per_usubjid_date
>   group:
>     - USUBJID
>     - --TESTCD
>     - $TIMING_VARIABLES
>   regex: "^\d{4}-\d{2}-\d{2}"
> ```
>
> Example: return the number of records where QNAM starts with "RACE" (matches RACE1, RACE2, RACE3, etc.) per USUBJID.
>
> ```yaml
> - operator: record_count
>   id: $race_records_in_dataset
>   filter:
>     QNAM: "RACE&"
>   group:
>     - "USUBJID"
> ```
>
> Example: return the number of records grouped by USUBJID.
>
> ```yaml
> - operator: record_count
>   id: $records_per_usubjid
>   group:
>     - USUBJID
> ```
>
> Example: return the number of records grouped by USUBJID where FLAGVAR = "Y".
>
> ```yaml
> - operator: record_count
>   id: $flagged_records_per_usubjid
>   group:
>     - USUBJID
>   filter:
>     FLAGVAR: "Y"
> ```

**Engine behavior:** filters are exact string matches ANDed together, with the upstream trailing `&` prefix form adopted; trailing `%`, `regex`, and `group_aliases` are not adopted. Without `group` the result is an `Int64` scalar; grouped counts are keyed by the declared column tuple.

**Example**

```{case} operations.standalone.record_count
```

### `group` (grouped `record_count`)

**Engine behavior:** `group` is a non-empty list of distinct column names, and a target row reads the count for its own key tuple or `0` when no source group exists. Cross-dataset sources are selected with `domain`; missing scan inputs make the result indeterminate rather than zero.

**Example**

```{case} operations.standalone.grouped_record_count
```

## distinct

> Get a distinct list of values for the given name.
>
> If a group list is specified, the distinct value list will be grouped by the variables within group.
> If a filter object is provided, only values for records that match the filter criteria are included in the distinct values.
> If `value_is_reference` is set to true, the target column contains the names of other columns, and the operation will check the referenced columns to ensure they exist in the associated dataset before adding them to the distinct list.
>
> If group is provided, group_aliases may also be provided to assign new grouping variable names so that results grouped by the values in one set of grouping variables can be merged onto a dataset according to the same grouping value(s) stored in different set of grouping variables. When both group and group_aliases are provided, columns are renamed according to corresponding list position (i.e., the 1st column in group is renamed to the 1st column in group_aliases, etc.). If there are more columns listed in group than in group_aliases, only the group columns with corresponding group_aliases columns will be renamed. If there are more columns listed in group_aliases than in group, the extra column names in group_aliases will be ignored. See record_count for an example of the use of group_aliases.
>
> ```yaml
> Check:
>   all:
>     - name: SSSTRESC
>       operator: equal_to
>       value: DEAD
>       value_is_literal: true
>     - name: $ds_dsdecod
>       operator: does_not_contain
>       value: DEATH
>       value_is_literal: true
> Operations:
>   - operator: distinct
>     domain: DS
>     name: DSDECOD
>     id: $ds_dsdecod
>     group:
>       - USUBJID
>     filter:
>       CAT: "CATEGORY 1"
>       SCAT: "SUBCATEGORY A"
> ```
>
> > below, `IDVAR` contains column names, the operation retrieves the value from each column for that row, checks the dataset associated with that column using the CO RDOMAIN. Columns that exist are added to the returns the distinct set.
>
> ```yaml
> Operations:
>   - domain: CO
>     id: $rdomain_variables
>     name: IDVAR
>     operator: distinct
>     value_is_reference: true
> ```

**Engine behavior:** the result is a sorted set of non-null text or supported numeric values. `group_aliases` and `value_is_reference` are not adopted. A grouped text result feeds the documented grouped containment forms and whole-cell membership: `col is_contained_by $id` fails when a non-empty `col` cell belongs to the set selected by that row's group key, while `is_not_contained_by` fails when it does not. ASCII case-insensitive variants fold the byte-exact comparison. Null and empty needles are never members, an absent/null key selects no members, and a missing needle or target key column skips the row scan. Grouped numeric results use the same row-keyed whole-cell membership for numeric columns and row-projected numeric operation needles (for example a scalar or grouped numeric aggregate `$id`); integer, binary floating-point, and supported decimal operands follow the numeric comparison type rules.

**Example**

```{case} operations.standalone.distinct
```

### Grouped `distinct`

**Engine behavior:** grouped `distinct` collects a non-null set per key tuple. A row-aligned membership check reads the set selected by its own key; an absent group reads the empty set.

**Example**

```{case} operations.grouped_distinct.cross_table
```

## minus

> Computes set difference: elements in `name` that are not in `subtract`. By default a standard [set difference](<https://en.wikipedia.org/wiki/Set_(mathematics)#Set_difference>) semantics (A ∖ B) is applied. Optional `order_insensitive` property allows to have the element order to be taken into consideration and only those `name` elements are removed which follow the same order as in `subtract` . Preserves order from the first list. Both `name` and `subtract` must reference other operation results (e.g., `$expected_variables`, `$dataset_variables`). When `subtract` is empty or missing, returns all elements from `name`. Can be computed and added to output variables to display missing elements in error results.
>
> ```yaml
> Operations:
>   - id: $expected_variables
>     operator: expected_variables
>   - id: $dataset_variables
>     operator: get_column_order_from_dataset
>   - id: $expected_minus_dataset
>     name: $expected_variables
>     operator: minus
>     subtract: $dataset_variables
>     order_insensitive: false
> ```

**Engine behavior:** `name` and `subtract` may be literal string lists or compatible list-producing operation references. `order_insensitive` is not adopted; `case_sensitive: false` compares through Unicode uppercase folding.

**Example**

```{case} operations.standalone.minus
```

## intersect

> Computes set intersection: elements in `name` that are also in `subtract` (A ∩ B). The result keeps the order in which elements first appear in `name`, and duplicates are removed. Null values never match. Both `name` and `subtract` must reference other operation results (e.g., `$column_order_from_library`, `$column_order_from_dataset`). If either `name` or `subtract` is empty or missing, the result is an empty list. Optional `case_sensitive` (default `true`): when set to `false`, values are compared case-insensitively and returned in uppercase. Can be used to compare only the variables that the library and the dataset have in common, for example to check their relative order.
>
> ```yaml
> Operations:
>   - id: $column_order_from_library
>     operator: get_column_order_from_library
>   - id: $column_order_from_dataset
>     operator: get_column_order_from_dataset
>   - id: $library_with_dataset_only
>     name: $column_order_from_library
>     operator: intersect
>     subtract: $column_order_from_dataset
> ```
>
> Given `$column_order_from_library` = `["STUDYID", "DOMAIN", "USUBJID", "AESEQ", "AETERM"]` and `$column_order_from_dataset` = `["STUDYID", "AETERM", "DOMAIN", "AESEQ", "AEXTRA"]`, `$library_with_dataset_only` will be:
>
> ```
> ["STUDYID", "DOMAIN", "AESEQ", "AETERM"]
> ```

**Engine behavior:** operands follow the same literal-list or operation-reference forms as `minus`. Matching preserves first occurrences, and `case_sensitive: false` returns the matched folded text.

## dataset_names

> Returns a list of the submitted dataset filenames in all uppercase
>
> ex. if TS.xpt, AE.xpt, EC.xpt, and SUPPEC.xpt are submitted -> [TS, AE, EC, SUPPEC] will be returned

**Engine behavior:** the result is the ordered, deduplicated, uppercase list of declared dataset `name` attributes in the submission inventory, including entries outside the rule scope. The operation takes no `name`, `filter`, `domain`, or `group`.

## extract_metadata

> Returns the requested dataset level metadata value for the current dataset. Possible name values are:
>
> - dataset_size
> - dataset_location
> - dataset_name
> - dataset_label
> - domain
> - is_ap
> - ap_suffix
>
> Example
>
> Input:
>
> Target domain: LB
>
> ```yaml
> - name: dataset_label
>   operator: extract_metadata
>   id: $dataset_label
> ```
>
> Output:
>
> ```
> Laboratory Test Results
> ```
>
> Example: ap_suffix
>
> Extracts the domain suffix (characters 3-4) from AP-related domains. For example, "FA" from "APFA" DOMAIN value.
>
> Input:
>
> Target domain: APFA
>
> ```yaml
> - name: ap_suffix
>   operator: extract_metadata
>   id: $ap_suffix
> ```
>
> Output:
>
> ```
> FA
> ```

**Engine behavior:** only `dataset_name` and `dataset_size` are adopted, read from declared metadata without loading table rows. The other upstream attribute names are currently unsupported.

## variable_exists

> Operation operates only on original submission datasets regardless of rule type. Flags an error if a column exists is in the submission dataset currently being evaluated.
>
> Rule Type: Domain Presence Check
>
> ```yaml
> Check:
>   all:
>     - name: $MIDS_EXISTS
>       operator: equal_to
>       value: true
>     - name: TM
>       operator: not_exists
> Operations:
>   - id: $MIDS_EXISTS
>     name: MIDS
>     operator: variable_exists
> ```

**Engine behavior:** this schema-only Boolean operation reads the target or an explicit `domain` source. Its rule-consumer shape is the documented Domain Presence Boolean equality form.

## variable_count

> Returns a mapping of variable names to the number of times that variable appears in a domain within the study.
>
> Input
>
> ```
> {
>   "AE": ["STUDYID", "DOMAIN", "USUBJID", "AETERM", "AEENDTC"],
>   "LB": ["STUDYID", "DOMAIN", "USUBJID", "LBTESTCD", "LBENDTC"]
> }
> ```
>
> Output
>
> ```
> {
>   "STUDYID": 2,
>   "DOMAIN": 2,
>   "USUBJID": 2,
>   "--TERM": 1,
>   "--TESTCD": 1,
>   "--ENDTC": 2
> }
> ```

**Engine behavior:** the adopted form is a scalar count for a required `name`, including the documented `--` suffix wildcard forms; the upstream all-variables mapping form is not adopted. It reads schema metadata only in the documented study-wide Dataset sensitivity shape.

## study_domains

> Returns a list of the domains in the study

**Engine behavior:** the result is the deduplicated submitted-domain list in first-occurrence order. It takes no scan keys and does not read table bodies.

## get_column_order_from_dataset

> Returns list of dataset columns in order
>
> ```yaml
> Check:
>   all:
>     - name: $column_order_from_dataset
>       operator: is_not_ordered_by
>       value: $column_order_from_library
> Operations:
>   - id: $column_order_from_library
>     operator: get_column_order_from_library
>   - id: $column_order_from_dataset
>     operator: get_column_order_from_dataset
> ```

**Engine behavior:** the result is the target schema's column names in physical schema order. It reads schema metadata only and takes no source selectors.

## get_countries

**Engine behavior:** returns sorted `alpha_3` codes from the bundled ISO/GENC country codelists selected by `codelist`.

## min_date and max_date

### max_date

> If no group is provided, returns the max date value in name. If group is provided, returns the max date value in name, within each unique set of the grouping variables.
>
> An optional `filter` limits which records are considered when finding the max date. Filter values are matched exactly, and a value ending in `&` matches any value starting with the text before it (e.g. `"PLACEBO&"` matches `PLACEBO1`, `PLACEBO2`, etc.). When more than one variable is given, a record must match all of them. The result is still returned for every record, including records excluded by the filter. If no records match the filter (overall, or within a group), the result is an empty string.
>
> ```yaml
> Check:
>   all:
>     - name: USUBJID
>       operator: is_contained_by
>       value: $ex_usubjid
>     - name: RFXENDTC
>       operator: not_equal_to
>       value: $max_ex_exstdtc
>     - name: RFXENDTC
>       operator: not_equal_to
>       value: $max_ex_exendtc
> Operations:
>   - operator: distinct
>     domain: EX
>     name: USUBJID
>     id: $ex_usubjid
>   - operator: max_date
>     domain: EX
>     name: EXSTDTC
>     id: $max_ex_exstdtc
>     group:
>       - USUBJID
>   - operator: max_date
>     domain: EX
>     name: EXENDTC
>     id: $max_ex_exendtc
>     group:
>       - USUBJID
> ```
>
> Example with filter: max EX.EXENDTC per subject, considering only placebo records
>
> ```yaml
> Operations:
>   - operator: max_date
>     domain: EX
>     name: EXENDTC
>     id: $max_ex_exendtc_placebo
>     filter:
>       EXTRT: "PLACEBO"
>     group:
>       - USUBJID
> ```

### min_date

> If no group is provided, returns the min date value in name. If group is provided, returns the min date value in name, within each unique set of the grouping variables.
>
> An optional `filter` limits which records are considered when finding the min date as described above in max_date.
>
> Example: RFSTDTC is greater than min AE.AESTDTC for the current USUBJID
>
> ```yaml
> Check:
>   all:
>     - name: "RFSTDTC"
>       operator: "date_greater_than"
>       value: "$ae_aestdtc"
> Operations:
>   - operator: "min_date"
>     domain: "AE"
>     name: "AESTDTC"
>     id: "$ae_aestdtc"
>     group:
>       - USUBJID
> ```
>
> Example with filter: min AE.AESTDTC per subject, considering only serious adverse events
>
> ```yaml
> Operations:
>   - operator: "min_date"
>     domain: "AE"
>     name: "AESTDTC"
>     id: "$ae_serious_aestdtc"
>     filter:
>       AESER: "Y"
>     group:
>       - USUBJID
> ```

**Engine behavior:** both operations scan text date cells and expose the earliest or latest complete local date as text; ungrouped results are scalar and grouped results are keyed. Their `filter` values are byte-exact, so the upstream trailing `&` prefix form described for these filters is not adopted.

## max

> If no group is provided, returns the max value in name. If group is provided, returns the max value in name, within each unique set of the grouping variables.
>
> ```yaml
> Check:
>   all:
>     - name: "$max_age"
>       operator: "greater_than"
>       value: "MAXAGE"
> Operations:
>   - operator: "max"
>     domain: "DM"
>     name: "AGE"
>     id: "$max_age"
> ```

**Engine behavior:** supported numeric and text columns are scanned exactly; grouped forms use the same key model as grouped `record_count`. The documented `use_rule_type_table` metadata-rowspace forms are adopted only in their rule-type-specific shapes.

## min

> If no group is provided, returns the min value in name. If group is provided, returns the min value in name, within each unique set of the grouping variables.
>
> ```yaml
> Check:
>   all:
>     - name: "$min_age"
>       operator: "less_than"
>       value: "MINAGE"
> Operations:
>   - operator: "min"
>     domain: "DM"
>     name: "AGE"
>     id: "$min_age"
> ```

**Engine behavior:** supported integer, binary floating-point, and decimal columns are scanned exactly, with null and NaN cells not contributing values. Decimal input preserves exact decimal comparison behavior.

## mean

> Example: AAGE > mean(DM.AGE), where AAGE is a fictitious NSV
>
> ```yaml
> Check:
>   all:
>     - name: "AAGE"
>       operator: "greater_than"
>       value: "$average_age"
> Operations:
>   - operator: "mean"
>     domain: "DM"
>     name: "AGE"
>     id: "$average_age"
> ```

**Engine behavior:** the mean is scalar-only over supported numeric columns; grouped `mean` is unsupported. Decimal input uses exact decimal arithmetic in a widened decimal result, while integer and binary floating input produce `Float64`.

## dy

> Calculates the number of days between the DTC and RFSTDTC. The Study Day value is incremented by 1 for each date following RFSTDTC. Dates prior to RFSTDTC are decreased by 1, with the date preceding RFSTDTC designated as Study Day -1 (there is no Study Day 0). All Study Day values are integers. Thus, to calculate Study Day:
>
> - --DY = (date portion of --DTC) - (date portion of RFSTDTC) + 1 if --DTC is on or after RFSTDTC
> - --DY = (date portion of --DTC) - (date portion of RFSTDTC) if --DTC precedes RFSTDTC
>
> This algorithm should be used across all domains.
>
> ```yaml
> Check:
>   all:
>     - name: --DY
>       operator: non_empty
>     - name: --DTC
>       operator: is_complete_date
>     - name: RFSTDTC
>       operator: is_complete_date
>     - name: --DY
>       operator: not_equal_to
>       value: $dy
> Operations:
>   - name: --DTC
>     operator: dy
>     id: $dy
> Match Datasets:
>   - Name: DM
>     Keys:
>       - USUBJID
> ```

**Engine behavior:** `dy` is implemented for the rule-bound joined study-day shape: a Basic `Match Datasets` join supplies the reference date, and the operation itself has no `domain` input. The joined row space and reporting behavior are documented under Match Datasets.

## map

> Allows the creation of a lookup table to take the values from multiple input columns and map them to values in an output column. The map parameter contains a list of objects. Each dictionary contains column names as properties that match the column names in the source dataset and an output property that will be returned as a result.
>
> If map has a single object and output is the only property specified on that object, this will function as a direct assignment.
>
> For example, given the following current dataset:
>
> ```
> id 	parent_entity 	parent_rel
> 1 	Timing 	relativeToFrom
> 2 	Something 	relativeToFrom
> 3 	Timing 	type
> ```
>
> and the following operation:
>
> ```yaml
> Operations:
>   - id: $codelist_code
>     operator: map
>     map:
>       - parent_entity: Timing
>         parent_rel: type
>         output: C201264
>       - parent_entity: Timing
>         parent_rel: relativeToFrom
>         output: C201265
> ```
>
> This will result in the following dataset:
>
> ```
> id 	parent_entity 	parent_rel 	$codelist_code
> 1 	Timing 	relativeToFrom 	C201265
> 2 	Something 	relativeToFrom 	None
> 3 	Timing 	type 	C201264
> ```
>
> The following operation:
>
> ```yaml
> Operations:
>   - id: $codelist_code
>     operator: map
>     map:
>       - output: C201264
> ```
>
> Will result in the following dataset:
>
> ```
> id 	parent_entity 	parent_rel 	$codelist_code
> 1 	Timing 	relativeToFrom 	C201264
> 2 	Something 	relativeToFrom 	C201264
> 3 	Timing 	type 	C201264
> ```

**Engine behavior:** map keys are exact string column matches and `output` is fixed text. The operation is row-aligned and is adopted only in the documented Record Data shape. Its text result can be consumed row-wise: as the `name` of `empty`/`non_empty`, membership, supported string, date-comparison, and regex leaves, or as the text operand of those leaves where the operator accepts a column/operation operand. Unmatched and null input rows project null and therefore follow the consuming leaf's ordinary missing-cell semantics.

## split_by

> Splits a dataset column by a given delimiter
>
> ```yaml
> Operations:
>   - name: PPSPEC
>     delimiter: ;
>     id: $ppspec_value
>     operator: split_by
> ```

**Engine behavior:** the delimiter is a nonempty literal byte string, never a regular expression. Split order, duplicates, and empty elements are preserved; empty input is `[""]`, and null input is an outer null list. The operation is row-aligned and is adopted only for Record Data without a join. Its list result feeds `empty`/`non_empty` row-wise and membership over the list elements. It also supports the four same-row forms `col is_contained_by $id`, `col is_not_contained_by $id`, `$id contains <literal>`, and `$id does_not_contain <literal>`. All element comparisons are byte-exact; an outer null list skips the row. Null and empty `col` cells are never members. In literal containment, `""` matches only an empty element: it is contained by `[""]` and `["A", ""]` but not by `[]` or `["A"]`.

## valid_external_dictionary_code and valid_external_dictionary_value

### valid_external_dictionary_value

> Returns true if the target variable contains a valid external dictionary value, otherwise false
>
> Can be case insensitive by setting case_sensitive attribute to false. It is true by default.
>
> Input:
>
> ```yaml
> Operations:
>   - operator: valid_external_dictionary_value
>     name: --DECOD
>     id: $is_valid_decod_value
>     external_dictionary_type: meddra
>     dictionary_term_type: PT
>     case_sensitive: false
> ```
>
> Output:
>
> ```
> [true, false, false, true]
> ```

### valid_external_dictionary_code

> Returns true if the target variable contains a valid external dictionary code, otherwise false
>
> Input:
>
> ```yaml
> Operations:
>   - operator: valid_external_dictionary_code
>     name: --COD
>     id: $is_valid_cod_code
>     external_dictionary_type: meddra
>     dictionary_term_type: PT
> ```
>
> Output:
>
> ```
> [true, false, false, true]
> ```

**Engine behavior:** these operations produce row-aligned Boolean lookup results using explicitly supplied dictionary reference data. They share the lookup and filter behavior of the corresponding external-dictionary checks; missing reference data is incomplete in rule evaluation. The Boolean result also feeds row-wise `empty`/`non_empty` presence leaves (both `true` and `false` are non-empty values).

## referenced_domain_variable_names

> Returns, for each record, the list of variable names in the study dataset whose domain matches the value in the column provided in `name` (typically `RDOMAIN`). Variable names come from the submitted data, not from the CDISC Library. If a domain is split across several datasets (for example QS1 and QS2), their variables are combined. Matching on the domain value is case-insensitive. Records with a null value, or a value that does not match any domain in the study, get an empty list.
>
> Input (SUPPLB), with study dataset LB containing STUDYID, DOMAIN, USUBJID, LBSEQ, ...
>
> ```yaml
> - id: $rdomain_variables
>   name: RDOMAIN
>   operator: referenced_domain_variable_names
> ```
>
> Output
>
> ```
> RDOMAIN  $rdomain_variables
> LB       ["DOMAIN", "LBSEQ", "STUDYID", "USUBJID", ...]
> XX       []
> ```

**Engine behavior:** the adopted rule shape is the child-reference `RDOMAIN` lookup beside a matching `Child` Match Datasets item, with `name: RDOMAIN` and `domain` equal to the child match selector. Other sibling operations, match shapes, or `name`/`domain` values are unsupported.

## global_max_variable_length, global_min_variable_length, and max_variable_value_length

**Engine behavior:** folds per-dataset variable-length summaries across the whole eligible submission for `Global Value Check with Variable Metadata`.

## variable_is_null

> Returns true if a variable is missing from the dataset or if all values within the variable are null or empty string. This operation first checks if the target variable exists in the dataset, and if it does exist, evaluates whether all its values are null or empty.
> The operation supports two sources via the `source` parameter:
>
> - **`submission`** : checks against the raw submission dataset
> - **`evaluation`** (default): checks against the evaluation dataset built based on the rule type
>
> ```yaml

**Engine behavior:** nulls, NaN, empty text, and ASCII-whitespace-only text count as missing, while numeric zero and `false` do not. `source: submission` and `use_rule_type_table: false` are accepted; the reserved evaluation-table forms are unsupported.

## define_variable_metadata

> If a target variable name is specified, returns the specified metadata in the define for the specified target variable.
>
> Input
>
> ```yaml
> - operator: define_variable_metadata
>   attribute_name: define_variable_label
>   name: LBTESTCD
>   id: $LBTESTCD_VARIABLE_LABEL
> ```
>
> Output
>
> ```
> Laboratory Test Code
> ```
>
> If no target variable name specified, returns a dictionary containing the specified metadata in the define for all variables.
>
> Input
>
> ```yaml
> - operator: define_variable_metadata
>   attribute_name: define_variable_label
>   id: $VARIABLE_LABEL
> ```
>
> Output
>
> ```
> {
>   "STUDYID": "Study Identifier",
>   "USUBJID": "Unique Subject Identifier",
>   "LBTESTCD": "Laboratory Test Code",
>   "...": "..."
> }
> ```

**Engine behavior:** the operation reads one typed scalar attribute from the resolved Define-XML `ItemDef` without scanning table rows. The adopted attributes are the variable name, label, origin type, collected flag, and codelist code; the upstream no-`name` dictionary form is not adopted.

These standalone operations read schema attributes without loading records. File size is the supplied byte count, not an estimate based on the Arrow table's memory use:

**Example**

```python
import pyarrow as pa
from core_rs import Operations

ae = pa.table({"AEDUR": pa.array([], type=pa.string())}).replace_schema_metadata(
    {"name": "ae", "file_size": "5368709121"}
)
dm = pa.table({"AGE": [42]}).replace_schema_metadata({"name": "dm"})

assert Operations.dataset_names([ae, dm, ae]) == ["AE", "DM"]
assert Operations.extract_metadata(ae, name="dataset_name") == "AE"
assert Operations.extract_metadata(ae, name="dataset_size") == 5368709121
```

## Dictionary version operations

> Returns true if the version of an external dictionary provided in the define.xml file matches the version parsed from the dictionary files.
>
> Input:
>
> ```yaml
> Operations:
>   - operator: valid_define_external_dictionary_version
>     id: $is_valid_loinc_version
>     external_dictionary_type: loinc
> ```
>
> Output:
>
> ```
> [true, true, true, true]
> ```

**Engine behavior:** `get_external_dictionary_version` and `get_define_external_dictionary_version` expose the two version strings as scalar operations. `valid_define_external_dictionary_version` compares those resolved versions byte-for-byte; it does not apply LOINC numeric version ordering.

**Example**

```python
from core_rs import DefineMetadata, ExternalDictionary, Operations

loinc = ExternalDictionary.from_files(
    "loinc",
    [("Loinc.csv", "LOINC_NUM,COMPONENT,STATUS,VersionLastChanged\n1000-1,Example,ACTIVE,2.74\n")],
    distribution_version="2.82",
)
define = DefineMetadata.from_xml("""
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3"
     xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.1.0">
    <CodeList OID="CL.LOINC"><ExternalCodeList Dictionary="LOINC" Version="2.74"/></CodeList>
  </MetaDataVersion></Study>
</ODM>
""")
assert Operations.get_external_dictionary_version(loinc) == "2.82"
assert Operations.get_define_external_dictionary_version(
    define, dictionary_type="loinc"
) == "2.74"
assert not Operations.valid_define_external_dictionary_version(define, loinc)
```

## Library operations

**Engine behavior:** Library queries read supplied IG/model metadata. Rule binding supports compatible scalar, list, and row-keyed operands. `name_referenced_variable_metadata` is unsupported.

### domain_is_custom

> Checks whether the domain is in the set of domains within the provided standard.
>
> Input
>
> Target Domain: XY
>
> Product: sdtmig
>
> Version: 3-4
>
> ```yaml
> Operations:
>   - operator: domain_is_custom
>     id: $domain_is_custom
> ```
>
> Output
>
> ```
> true
> ```

**Engine behavior:** a domain absent from the IG is custom even when the model knows it.

### related_domain_is_custom

> Checks whether the related domain (for example, the parent domain of a SUPP or RELREC dataset) is not present in the set of standard domains for the provided standard and version. This is useful for determining whether relationships point to non-standard or custom domains.
>
> Input
>
> Target Domain: SUPPEX
>
> Product: sdtmig
>
> Version: 3-4
>
> ```yaml
> Operations:
>   - operator: related_domain_is_custom
>     id: $related_domain_is_custom
> ```
>
> Output
>
> ```
> true
> ```

**Engine behavior:** this applies the same IG-only custom-domain test to the target entry's declared parent domain.

### domain_label

> Returns the label for the domain the operation is executing on within the provided standard.
>
> Input.
>
> Target Domain: LB
>
> Product: sdtmig
>
> Version: 3-4
>
> ```yaml
> Operations:
>   - operator: domain_label
>     id: $domain_label
> ```
>
> Output
>
> ```
> Laboratory Test Results
> ```

**Engine behavior:** labels come from the IG only; an unknown domain yields null in standalone use.

### standard_domains

> Returns a list of valid SDTM domain names from the standard metadata. This can be used to compare extracted suffixes from DOMAIN values or dataset names.
>
> Input
>
> Product: sdtmig
>
> Version: 3-4
>
> ```yaml
> Operations:
>   - operator: standard_domains
>     id: $valid_domain_names
> ```
>
> Output
>
> ```
> ["AE", "CM", "DM", "FA", "LB", "QS", ...]
> ```

**Engine behavior:** the result lists IG domain codes in ordinal order, optionally restricted by class.

### expected_variables

> Returns the expected ("Core" = Exp ) variables for the domain in the current standard Variable Metadata for custom domains will pull from the model while non-custom domains will be from the IG and Model.
>
> Input:
>
> Target Domain: LB
>
> Product: sdtmig
>
> Version: 3-4
>
> ```yaml
> - operator: expected_variables
>   id: $expected_variables
> ```
>
> Output:
>
> ```
> ["LBCAT", "LBORRES", "LBORRESU", "..."]
> ```

### required_variables

> Returns the required variables ( "Core" = Req ) for a given domain and standard Variable Metadata for custom domains will pull from the model while non-custom domains will be from the IG and Model.
>
> Input:
>
> Target Domain: LB
>
> Product: sdtmig
>
> Version: 3-4
>
> ```yaml
> - operator: required_variables
>   id: $required_variables
> ```
>
> Output:
>
> ```
> ["STUDYID", "DOMAIN", "USUBJID", "LBSEQ", "LBTESTCD", "LBTEST"]
> ```

### permissible_variables

> Returns the permissible variables ("Core" = Perm ) for a given domain and standard Variable Metadata for custom domains will pull from the model while non-custom domains will be from the IG and Model.
>
> Input:
>
> Target Domain: LB
>
> Product: sdtmig
>
> Version: 3-4
>
> ```yaml
> - operator: permissible_variables
>   id: $permissible_variables
> ```
>
> Output:
>
> ```
> ["LBGRPID", "LBREFID", "LBSPID", "..."]
> ```

### variable_names

> Returns the set of variable names from the library for the given standard. This operation extracts all variable names across all domains in the specified standard's library metadata.
>
> Input:
>
> Validation Standard: sdtmig
> Validation Version: 3-4
>
> ```yaml
> - operator: variable_names
>   id: $all_variables
> ```
>
> Output:
>
> ```
> ["STUDYID", "DOMAIN", "USUBJID", "SUBJID", "RFSTDTC", "RFENDTC", "SITEID", "AGE", "AGEU", "SEX", "RACE", "ETHNIC", "ARMCD", "ARM", "ACTARMCD", "ACTARM", "COUNTRY", "DMDTC", "DMDY", "AETERM", "AEDECOD", "AECAT", "AESCAT", "AEPRESP", "AEBODSYS", "AEBDSYCD", "AESOC", "AESOCCD", "AELLT", "AELLTCD", "AEHLT", "AEHLTCD", "AEHLGT", "AEHLGTCD", "AEPTCD", "AESTDTC", "AEENDTC", "AESTDY", "AEENDY", "AEDUR", "AESER", "AESEV", "AEACN", "AEREL", "AEOUT", "AESCAN", "AESCONG", "AESDISAB", "AESDTH", "AESHOSP", "AESLIFE", "AESOD", "AECONTRT", "AETOXGR", "LBTESTCD", "LBTEST", "LBCAT", "LBSCAT", "LBSPEC", "LBMETHOD", "LBORRES", "LBORRESU", "LBORNRLO", "LBORNRHI", "LBSTRESC", "LBSTRESN", "LBSTRESU", "LBSTNRLO", "LBSTNRHI", "LBNRIND", "LBNAM", "LBSPEC", "LBANTREG", "LBFAST", "LBDRVFL", "LBTOX", "LBTOXGR", "LBSTDTC", "LBENDTC", "LBSTDY", "LBENDY", "LBTPT", "LBTPTNUM", "LBELTM", "LBTPTREF", "LBRFTDTC", "..."]
> ```

### get_column_order_from_library

> Fetches column order for a given domain from the CDISC library. The lists with column names are sorted in accordance to "ordinal" key of library metadata.
> Optionally Filters variables based on specified metadata criteria.
>
> Rule Type: Variable Metadata Check
>
> ```yaml
> Check:
>   all:
>     - name: variable_name
>       operator: is_not_contained_by
>       value: $ig_variables
> Operations:
>   - id: $ig_variables
>     operator: get_column_order_from_library
>     key_name: "role" # role, core, etc
>     key_value: "Exp" # Timing, Req, Exp, Perm, etc
> ```

**Engine behavior:** the adopted operation returns the unfiltered logical Library column order; the upstream optional metadata-filter keys are not adopted on this operation.

### get_model_column_order

> Fetches column order for a given model class from the CDISC library. The lists with column names are sorted in accordance to "ordinal" key of library metadata.
>
> Rule Type: Variable Metadata Check
>
> ```yaml
> Check:
>   all:
>     - name: variable_name
>       operator: is_not_contained_by
>       value: $model_variables
> Operations:
>   - id: $model_variables
>     operator: get_model_column_order
> ```

**Engine behavior:** a loaded model is required, with the target domain and class supplying the model context.

### get_parent_model_column_order

> Fetches column order for a given SUPP's parent model class from the CDISC library. The lists with column names are sorted in accordance to "ordinal" key of library metadata.
>
> ```yaml
> Check:
>   all:
>     - operator: is_not_contained_by
>       value: $parent_model_variables
> Operations:
>   - id: $parent_model_variables
>     operator: get_parent_model_column_order
> ```

**Engine behavior:** the parent comes only from the target entry’s declared parent-domain metadata; none is inferred from the dataset name. Rule binding is the restricted Record Data / Record shape.

### get_model_filtered_variables

> Fetches variable level library model properties filtered by the provided key_name and key_value
>
> Example
>
> Input
>
> Target Domain: LB
>
> Product: sdtmig
>
> Version: 3-4
>
> ```yaml
> - operator: get_model_filtered_variables
>   id: $model_filtered_variables
>   key_name: "role"
>   key_value: "Timing"
> ```
>
> Output
>
> ```
> ["VISITNUM", "VISIT", "VISITDY", "TAETORD", "..."]
> ```

**Engine behavior:** only `key_name: role` is adopted; the role value matches exactly.

### get_dataset_filtered_variables

> Filters variables from the dataset based on specified metadata criteria. Returns a list of variable names that exist in the dataset and match the filter criteria.
>
> ```yaml
> - operator: get_dataset_filtered_variables
>   id: $timing_variables
>   key_name: "role"
>   key_value: "Timing"
> ```

**Engine behavior:** only `key_name: role` is adopted. The Library candidates are intersected with the submitted schema while preserving Library order.

### label_referenced_variable_metadata

> Generates a dataframe where each record in the dataframe is the library ig variable metadata corresponding with the variable label found in the column provided in name. The metadata column names are prefixed with the string provided in `id`.
>
> Input
>
> Target Dataset: SUPPLB
>
> Product: sdtmig
>
> Version: 3-4
>
> Dataset:
>
> ```
> {
>   "STUDYID": ["STUDY1", "STUDY1", "STUDY1"],
>   "USUBJID": ["SUBJ1", "SUBJ1", "SUBJ1"],
>   "QLABEL": ["Toxicity", "Viscosity", "Analysis Method"]
> }
> ```
>
> Rule:
>
> ```yaml
> - operator: label_referenced_variable_metadata
>   id: $qlabel_referenced_variable_metadata
>   name: "QLABEL"
> ```
>
> Output
>
> ```
> {
>   "STUDYID": ["STUDY1", "STUDY1", "STUDY1"],
>   "USUBJID": ["SUBJ1", "SUBJ1", "SUBJ1"],
>   "QLABEL": ["Toxicity", "Viscosity", "Analysis Method"],
>   "$qlabel_referenced_variable_metadata_name": ["LBTOX", null, "LBANMETH"],
>   "$qlabel_referenced_variable_metadata_role": [
>     "Variable Qualifier",
>     null,
>     "Record Qualifier"
>   ],
>   "$qlabel_referenced_variable_metadata_ordinal": [44, null, 38],
>   "$qlabel_referenced_variable_metadata_core": ["Req", "Req", "Req"],
>   "$qlabel_referenced_variable_metadata_label": ["Toxicity", null, "Analysis Method"]
> }
> ```

**Engine behavior:** the upstream dataframe-producing form is represented as row-aligned lists of the selected `name` or `role` attribute. Only the restricted row-keyed rule-consumer shapes are adopted.

### get_library_class_domains

> Returns the list of domains for a given class from the CDISC Library Implementation Guide. This operation retrieves all domains that belong to a specified class (e.g., "TRIAL DESIGN", "FINDINGS", "EVENTS") based on the current standard and version. The operation uses the standard and version from the validation context as well as the optional `domain_class` parameter which is the name of the class to filter by (e.g., "TRIAL DESIGN", "FINDINGS", "EVENTS", "INTERVENTIONS). NOTE: Class names are case-sensitive and should match the Library metadata format. If no `domain_class` parameter is provided, the operation returns all domains across all classes in the Implementation Guide:
>
> ```yaml
> - operator: get_library_class_domains
>   id: $trial_design_domains
>   domain_class: "TRIAL DESIGN"
> ```

**Engine behavior:** class selection follows the exact class spelling in the loaded Library document when using this operation.

The standalone queries share one explicitly loaded `LibraryMetadata` object:

**Example**

```python
from core_rs import LibraryMetadata, Operations

library = LibraryMetadata.from_json("sdtmig", "3-4", ig_json, model_json=model_json)
assert Operations.domain_is_custom(library, "XY") is True
assert Operations.domain_label(library, "EC") == "EC as collected"
assert Operations.standard_domains(library, domain_class="Events") == ["EC"]
assert Operations.get_library_class_domains(library, domain_class="Events") == ["EC"]
assert Operations.related_domain_is_custom(library, "XX") is True
assert Operations.variable_names(library) == [
    "DMROUTE", "UNLABELLED", "STUDYID", "ECSEQ", "ECROUTE",
]
assert Operations.get_column_order_from_library(library, "EC") == [
    "STUDYID", "USUBJID", "ECSEQ", "ECDECOD", "ECROUTE", "ECDTC",
]
assert Operations.expected_variables(library, "EC") == ["ECROUTE"]
assert Operations.required_variables(library, "EC", dataset_class="Events") == [
    "STUDYID", "USUBJID",
]
assert Operations.permissible_variables(library, "EC", dataset_class="Events") == [
    "ECSEQ", "ECDECOD",
]
assert Operations.get_model_column_order(library, "EC") == [
    "STUDYID", "USUBJID", "ECSEQ", "ECDECOD", "ECDTC",
]
assert Operations.get_model_filtered_variables(
    library, "EC", key_name="role", key_value="Timing"
) == ["ECDTC"]
assert Operations.get_parent_model_column_order(
    library, "EC", parent_class="Events"
) == Operations.get_model_column_order(library, "EC", dataset_class="Events")
assert Operations.label_referenced_variable_metadata(
    library, "Route of Administration", attribute_name="name"
) == ["DMROUTE", "ECROUTE"]
```

## CT operations

**Engine behavior:** controlled-terminology operations read supplied CT packages, catalogs, and selections. Rule binding supports compatible scalar, whole-table list, and row-keyed list operands.

### codelist_terms

> Returns a list of valid codelist/term values. Used for evaluating whether NCI codes, submission values or NCI preferred terms are valid based on controlled terminology. Expects three parameters: `codelists` which is a list of the codelist submission value(s) to retrieve, `level` which is the level of data (either "codelist" or "term") at which to return data from, and `returntype` which is the type of values to return: "code" for NCI Code(s), "value" for submission value(s), or "pref_term" for NCI preferred term(s).
>
> ```yaml
> - Check:
>     - all:
>         - name: PPSTRESU
>           operator: is_not_contained_by
>           value: $terms
>         - name: $extensible
>           operator: equal_to
>           value: true
> - Operations:
>     - id: $terms
>       operator: codelist_terms
>       codelists:
>         - PKUDUG
>       level: term
>       returntype: value
>     - id: $extensible
>       codelist: PKUDUG
>       operator: codelist_extensible
> ```
>
> If `ct_package_type`, `version`, and `codelist_code` parameters are provided, it will instead attach a new column containing the term for each combination provided in the source dataset. If a column name is provided as:
>
> - `term_code`, it will find term information using the term codes in the specified column.
> - `term_value`, it will find term information using the term submission values in the specified column.
> - `term_pref_term`, it will find term information using the term preferred terms in the specified column.
>
> Only one of `term_code`, `term_value` or `term_pref_term` can be provided. The term information returned will depend on the value of the `returntype` parameter, as described above. If `returntype` is not specified, specifying `term_code` will return the term submission value and specifying either `term_value` or `term_pref_term` will return the term code.

**Engine behavior:** the fixed-package form adopts a nonempty `codelists` list, `level` (`term` or `codelist`), and `returntype` (`code` or `value`). The upstream row-keyed forms are outside the adopted subset.

### codelist_extensible

> Returns a Series indicating whether a specified codelist is extensible. Used in conjunction with codelist_terms to determine if values outside the codelist are acceptable. From the above example, $extensible will contain a bool if the codelist PKUDUG is extensible in all rows of the column.
>
> If ct_package_type, version, and codelist_code parameters are provided, it will instead attach a new column containing the extensible value for each combination provided in the source dataset.

**Engine behavior:** the fixed-package form takes one exact codelist name. The result is `true`, `false`, or null when the codelist has no `extensible` attribute. The upstream row-keyed form is unsupported.

### define_extensible_codelists

> Returns a list of valid extensible codelist term's submission values. Used for evaluating whether submission values are valid based on controlled terminology. Expects the parameter codelists which is a list of the codelist submission value(s) to retrieve. If the codelist argument is ["All"] will return all extensible terms for the CT in a list.
>
> ```yaml
> {
>   "id": "$ext_value",
>   "codelist": ["ALL"],
>   "operator": "define_extensible_codelists",
> }
> ```

**Engine behavior:** this reads extended values from the supplied Define-XML only; no CT package body is involved. Rule items adopt the plural `codelists` key, not the singular spelling.

### get_codelist_attributes

> Fetches controlled terminology attribute values from CT packages. Runs in one of two modes:
>
> - **Row-specific:** when `version` names a column in the dataset, each row's CT package is built from the `name` and `version` columns (e.g., SDTMIG → "sdtmct-{version}"). When the `name` column contains "CDISC" or "CDISC CT", the validation run's standard determines the package prefix.
> - **Static:** when `version` is omitted or is not a dataset column, the CT packages come from the validation run (`-ct`). If no packages are provided, `version` is used as a literal version (e.g., `2024-09-27`, or a full name such as `sdtmct-2024-09-27`). Every row receives the same set of values.
>
> `ct_conditions` optionally filters the codelists/terms searched, in either mode.
>
> **Parameters:**
>
> - `ct_attribute` (required): Attribute to extract - `"Term CCODE"`, `"Codelist CCODE"`, `"Term Value"`, `"Codelist Value"`, `"Term Preferred Term"`, `"Definition"`, or `"Synonyms"`
> - `name`: Column containing the CT reference (e.g., "TSVCDREF"). Required for row-specific mode.
> - `version`: Column containing the CT version (e.g., "TSVCDVER") for row-specific mode, or a literal version/list of versions for static mode.
> - `ct_conditions`: List of `{key: value}` filters, combined with AND. Supported keys: `Codelist Code`, `Codelist Value`, `Codelist Name`, `Extensible`, `Term CCODE`, `Term Value`, `Term Preferred Term`, `Definition`. A value of `null` matches a missing/empty field.
>
> Row-specific example:
>
> ```yaml
> - id: $VALID_TERM_CODES
>   name: TSVCDREF
>   operator: get_codelist_attributes
>   ct_attribute: Term CCODE
>   version: TSVCDVER
> ```
>
> Static example (all DOMAIN codelist term codes from the run's CT packages):
>
> ```yaml
> - id: $domain_lib_ccode
>   operator: get_codelist_attributes
>   name: DOMAIN
>   ct_attribute: Term CCODE
>   ct_conditions:
>     - Codelist Code: C66734
> ```
>
> **Note:** if using this operator with Excel data, you must put the CT package versions contained within your data in the Library tab for it to work properly. In static mode, if no CT packages are provided and no literal `version` is given, the operation returns empty sets.

**Engine behavior:** `ct_attribute` is one of `Term Signification`, `Term CCODE`, or `Codelist Code`; condition keys are limited to `Codelist Code`, `Extensible`, and `Standard Type`. Fixed package selection and the documented row-keyed version form are adopted, with other row-keyed shapes unsupported.

### valid_codelist_dates

> Returns the valid terminology package dates for a given standard.
>
> Given a list of terminology packages:
>
> ```
> [
>   "sdtmct-2023-10-26",
>   "sdtmct-2023-12-13",
>   "adamct-2023-12-13",
>   "cdashct-2023-05-19"
> ]
> ```
>
> and standard: sdtmig
>
> the operation will return:
>
> ```
> ["2023-10-26", "2023-12-13"]
> ```
>
> By default, the standard is as specified when running validation - as the validation runtime parameter and/or as specified in the rule header - and the list of terminology packages is obtained from the current cache. If required, the default standard may be overridden using the optional ct_package_types parameter. For example, given the same list of terminology packages, the following operation:
>
> ```yaml
> Operations:
>   - operator: valid_codelist_dates
>     id: $valid_dates
>     ct_package_types:
>       - SDTM
>       - CDASH
> ```
>
> will return:
>
> ```
> ["2023-05-19", "2023-10-26", "2023-12-13"]
> ```

**Engine behavior:** publication dates come from the explicitly supplied CT package-id catalog and selected package family. Rule items adopt the optional `ct_package_types` selection only. When `ct_package_types` is omitted on `valid_codelist_dates`, rule evaluation reads the target table's Define-selected Library IG product as the standard, or the default library without a target table.

### Additional CT operation forms

**Engine behavior:** `define_extended_terms_in_ct` joins Define-XML extended values against CT terms. The `row_codelist_attributes` constructor exposes the row-specific form of [`get_codelist_attributes`](#get_codelist_attributes) for code-built rules.

The standalone CT queries read explicitly constructed package data:

**Example**

```python
import json
from core_rs import CtMetadata, Operations

package = CtMetadata.from_json(
    "sdtmct-2024-09-27",
    json.dumps(
        {
            "version": "2024-09-27",
            "codelists": [
                {
                    "conceptId": "C85494",
                    "submissionValue": "PKUNIT",
                    "extensible": "true",
                    "terms": [
                        {"conceptId": "C28253", "submissionValue": "mg"},
                        {"conceptId": "C48155", "submissionValue": "g"},
                    ],
                },
                {
                    "conceptId": "C77777",
                    "submissionValue": "NONEXT",
                    "extensible": "false",
                    "terms": [{"conceptId": "C70001", "submissionValue": "aa"}],
                },
                {
                    "conceptId": "C11111",
                    "submissionValue": "NOEXT",
                    "terms": [{"conceptId": "C90001", "submissionValue": "zz"}],
                },
            ],
        }
    ),
)

assert Operations.codelist_terms(
    package, codelists=["pkunit"], level="term", returntype="value"
) == ["mg", "g"]
assert Operations.codelist_terms(
    package, codelists=["PKUNIT"], level="term", returntype="code"
) == ["C28253", "C48155"]
assert Operations.codelist_extensible(package, codelist="PKUNIT") is True
assert Operations.codelist_extensible(package, codelist="NONEXT") is False
# An absent `extensible` attribute is `None`, not `False`.
assert Operations.codelist_extensible(package, codelist="NOEXT") is None
```

#### Runnable CT unit comparison

The YAML and code-built rules use an explicitly loaded CT package and produce identical results.

```python
import json
import pyarrow as pa
from core_rs import (
    BooleanLogic, CtMetadata, Operations, Operator, ReferenceData,
    Rule, evaluate_rule,
)
from core_rs import operations as ops

ct = CtMetadata.from_json("sdtmct-2025-03-28", json.dumps({
    "version": "2025-03-28",
    "codelists": [{"conceptId": "C85494", "submissionValue": "PKUNIT",
                   "terms": [{"conceptId": "C28253",
                              "submissionValue": "mg"}]}],
}))
conditions = [{"Codelist Code": "C85494"}]
assert Operations.get_codelist_attributes(
    [ct], ct_attribute="Term Signification", ct_conditions=conditions,
) == ["mg"]
references = ReferenceData(ct_packages=[ct])
table = pa.table({"PPTEST": ["Clearance", "normalized", "Clearance"],
                  "PPORRESU": ["mg", "furlong", "furlong"]})
rule = Rule.record_data(
    check=BooleanLogic.all([
        Operator.not_matches_regex("PPTEST", "(?i)norm|by"),
        Operator.is_not_contained_by("PPORRESU", set_id="$PKUNIT"),
    ]),
    operations=[ops.get_codelist_attributes(
        "$PKUNIT", ct_attribute="Term Signification",
        ct_conditions=conditions,
    )],
    rule_id="SPEC-EXAMPLE", message="Unlisted unit",
    sensitivity="record",
    output_variables=["PPTEST", "PPORRESU"],
)
yaml = """
Core: {Id: SPEC-EXAMPLE, Version: '1', Status: Draft}
Description: Check units for non-normalized parameters.
Authorities: [{Organization: Example}]
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Operations:
  - id: $PKUNIT
    operator: get_codelist_attributes
    name: PKUNIT
    ct_attribute: Term Signification
    ct_conditions: [{Codelist Code: C85494}]
Check:
  all:
    - {name: PPTEST, operator: not_matches_regex, value: '(?i)norm|by'}
    - {name: PPORRESU, operator: is_not_contained_by, value: $PKUNIT}
Outcome: {Message: Unlisted unit, Output Variables: [PPTEST, PPORRESU]}
"""
expected = rule.evaluate([table], references=references)
assert expected.to_dict() == evaluate_rule(
    yaml, [table], references=references
).to_dict()
(report,) = expected.reports
assert (report.status, report.outcome) == ("succeeded", "fail")
(finding,) = report.findings
assert dict(finding.values) == {
    "PPTEST": "Clearance", "PPORRESU": "furlong"
}
```

## Code-built operations

**Engine behavior:** `core_rs.operations` constructors declare the same operation items for a code-built rule; they do not evaluate until the rule runs. Operation references can be passed as `$id` strings or `OperationRef` objects in compatible operand positions, while the standalone `Operations` API evaluates immediately.

### Example: `record_count`

```{case} operations.code_built.record_count
```

### Example: `distinct`

```{case} operations.code_built.distinct
```

## Standalone aggregation

**Engine behavior:** the standalone `Operations` methods evaluate the same count, distinct, date, and numeric aggregations directly over caller-supplied tables. They use the stricter programmer-facing contract: missing columns, malformed filters, and incompatible dtypes raise instead of producing rule diagnostics.

### Example: grouped `distinct`

```{case} operations.standalone.grouped_distinct
```

### Example: grouped `max_date`

```{case} operations.standalone.grouped_max_date_by
```

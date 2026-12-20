# Match Datasets (Merge)

**Engine behavior:** the non-pivoted inner and left joins shown upstream are adopted, along with the supplemental-qualifier pivot, RELREC pairing, and the recognized child-reference shape. Join keys never match nulls, empty strings, or NaN; an inner join that produces no pairs is `skip` rather than a data violation.

## Non pivoted relationship - unique check variable names

> > Matching on MH.USUBJID = DM.USUBJID: MH.MHENDTC >= DM.RFSTDTC
>
> ```yaml
> Rule Type: Date Arithmetic
> Check:
>   all:
>     - name: MHENDTC
>       operator: date_greater_than_or_equal_to
>       value: RFSTDTC
> Match Datasets:
>   - Name: DM
>     Keys:
>       - USUBJID
> ```

**Engine behavior:** the upstream `Date Arithmetic` rule type is not adopted; the example uses `Record Data` with the same date comparison and join.

**Example**

```{case} match.non_pivoted_relationship_date_comparison
```

## Non pivoted relationship - shared check variable names

> > Matching on --.VISITNUM = TV.VISITNUM: --.VISITDY != TV.VISITDY
>
> ```yaml
> Check:
>   all:
>     - name: VISITDY
>       operator: not_equal_to
>       value: TV.VISITDY
> Match Datasets:
>   - Name: TV
>     Keys:
>       - VISITNUM
> ```

**Engine behavior:** `{Dataset}.{VARIABLE}` selects a column from the matched dataset in adopted operand and output positions; unqualified names resolve left-first.

**Example**

```{case} match.non_pivoted_relationship_shared_check_variable_names
```

## Non pivoted relationship - non-matching key variable names

> Allows for joining datasets with parent datasets using non-matching key variable names. The `Left` key is the name of the variable in the parent dataset and the `Right` key is the name of the variable in the dataset whose name is specified in `Name`.
>
> > Condition: If specimen type is specified in RELSPEC and BS, the values should be the same in both datasets.
>
> > Rule: Matching on RELSPEC.USUBJID = BS.USUBJID and RELSPEC.REFID = BS.BSREFID: RELSPEC.SPEC != BS.BSSPEC
>
> ```yaml
> Check:
>   all:
>     - name: SPEC
>       operator: not_equal_to
>       value: BSSPEC
> Match Datasets:
>   - Name: BS
>     Keys:
>       - USUBJID
>       - Left: REFID
>         Right: BSREFID
> Scope:
>   Domains:
>     Include:
>       - RELSPEC
> ```

**Engine behavior:** every key pair must match for rows to join.

**Example**

```{case} match.non_pivoted_relationship_rel_spec_comparison
```

## Non pivoted relationship - left join

> Allows for joining datasets with parent datasets, keeping all records from the parent dataset and only records with matching key values from the dataset whose name is specified in `Name`. `Join Type` may be `inner` or `left`. If `Join Type` is not specified, an inner join is performed (i.e., only records with matching key values in both datasets are kept).
>
> > Condition: Extracted or aliquoted specimens should have a parent specimen identified in the RELSPEC dataset.
>
> > Rule: Matching on BE.USUBJID = RELSPEC.USUBJID and BE.BEREFID = RELSPEC.REFID: BEDECOD in ("EXTRACTING", "ALIQUOTING") AND RELSPEC.PARENT is empty
>
> Reports extracting/aliquoting records from BE where:
>
> - There is a matching record in RELSPEC, but PARENT is empty
> - There is no matching record in RELSPEC.
>
> ```yaml
> Check:
>   all:
>     - any:
>         - name: BEDECOD
>           operator: equal_to
>           value: EXTRACTING
>         - name: BEDECOD
>           operator: equal_to
>           value: ALIQUOTING
>     - name: PARENT
>       operator: empty
> Match Datasets:
>   - Name: RELSPEC
>     Keys:
>       - USUBJID
>       - Left: BEREFID
>         Right: REFID
>     Join Type: left
> Scope:
>   Domains:
>     Include:
>       - BE
> ```

**Engine behavior:** duplicate right-side keys produce every pair; unmatched left rows evaluate with null right-side cells.

**Example**

```{case} match.non_pivoted_relationship_left_join
```

## Child to Parent Merge (Child: true)

> By default, dataset merging follows a **parent → child** direction, where the parent dataset (specified in Scope) is merged with the child datasets (specified in Match Datasets). The `Child: true` property reverses this direction to perform a **child → parent** merge.
>
> When `Child: true` is specified:
> - The dataset specified in `Name` becomes the primary dataset (child)
> - The parent dataset (based on RDOMAIN) becomes the secondary dataset being merged in
> - All records from the child dataset are preserved
> - Only matching records from the parent dataset are included
>
> > Rule: Matching on AE.USUBJID = DM.USUBJID, Check DM records with their corresponding AE values based on USUBJID.  Also checks RELREC which is matched on DOMAIN and USUBJID.  Note: the child is the left dataset in the merge so RDOMAIN must be left
>
> ```yaml
> Match Datasets:
>   - Name: DM
>     Keys:
>       - USUBJID
>     Child: true
>   - Name: RELREC
>     Keys:
>       - USUBJID
>       - Left: RDOMAIN
>         Right: DOMAIN
>     Child: true
> Scope:
>   Domains:
>     Include:
>       - DM
>       - RELREC
> ```

**Engine behavior:** the child-reference shape is recognized for `SUPP--`, `CO`, and `RELREC` items rather than implementing it as a general row-multiplying merge. Populated `RDOMAIN`/`IDVAR`/`IDVARVAL` references are checked against the referenced parent rows without changing the child row coordinates.

## Pivoted (Supp/VL) relationship

> When a Supp-- is specified, the system filters a parent dataset using a supplementary dataset that defines allowed column-value pairs. The supplementary dataset must contain two columns - one specifying which columns to filter in the parent dataset (IDVAR) and another containing the allowed values (IDVARVAL) - enabling complex filtering.  If these are blank, it will merge on Keys and still perform the pivot using the QNAM/QVAL.
>
>
> > If your Supp-- dataset looks like below, it will 'add the QNAM/QVAL data to rows where ECSEQ is 100 or 101 AND ECNUM is 105'
> ```
> IDVAR    IDVARVAL
> ECSEQ    100
> ECSEQ    101
> ECNUM    105
> ```
>
> > Record present in SUPPAE where SUPPAE.QNAM=AESOSP and AESMIE != 'Y'
>
> ```yaml
> Check:
>   all:
>     - name: QNAM
>       operator: equal_to
>       value: AESOSP
>     - any:
>         - name: AESMIE
>           operator: not_exists
>         - name: AESMIE
>           operator: not_equal_to
>           value: Y
> Match Datasets:
>   - Name: SUPPAE
>     Keys:
>       - USUBJID
> ```

**Engine behavior:** a `SUPP<domain>` match pivots consumed `QNAM` values onto parent rows without multiplying rows. Keys other than exactly `USUBJID`, explicit join types, and unrelated wildcard forms remain unsupported.

## RELREC Relationship

> Allows for joining datasets with parent datasets using conditions specified in RELREC dataset
>
> > Condition: Related record present in parent domain dataset
>
> > Rule: FAOBJ in (--TERM, --TRT, --DECOD)
>
> ```yaml
> Check:
>   all:
>     - name: FAOBJ
>       operator: not_equal_to
>       value: RELREC.__TERM
>     - name: FAOBJ
>       operator: not_equal_to
>       value: RELREC.__TRT
>     - name: FAOBJ
>       operator: not_equal_to
>       value: RELREC.__DECOD
> Match Datasets:
>   - Name: RELREC
>     Wildcard: __
> Outcome:
>   Message:
>     Related record is present in the parent domain dataset and FAOBJ is not
>     in (--TERM, --TRT, --DECOD)
>   Output Variables:
>     - FAOBJ
>     - RELREC.__TERM
>     - RELREC.__TRT
>     - RELREC.__DECOD
> Rule Type: Record Data
> Scope:
>   Classes:
>     Include:
>       - FINDINGS
>   Domains:
>     Include:
>       - FA
> ```

**Engine behavior:** relationship rows pair records through `(STUDYID, USUBJID, RELID)` and the wildcard selects the counterpart domain. `RELREC.{VARIABLE}` reads the actual matched counterpart column; when no pairs exist the check is `skip`.

## Wildcard Property

> The Wildcard property creates a dynamic pattern that substitutes for domain prefixes in SDTM variable names. This allows you to write rules that work across multiple domains without having to specify each domain-specific variable separately.
>
> - The default wildcard is `**` if not specified
> - Using `--` (two hyphens) is not recommended as the engine has built-in logic to replace the "--" pattern with the current domain name. This happens early in the processing pipeline.
> - Choose the wildcard pattern that makes your rules most readable (`__` or `**` are both common choices)
> - reference variables in your check will match your wildcard i.e. RELREC.__TERM

**Engine behavior:** the RELREC wildcard forms needed by relationship pairing are adopted; other wildcard uses remain unsupported.

## Joined grouped count (`Sensitivity: Group`)

**Engine behavior:** a Basic join can combine with grouped operations: the operation evaluates once over its source rows, and each joined row reads the result for its own group. Record findings can then be regrouped under `Grouping_Variables` resolved in the joined row space.

## Joined trial-arm order (`Sensitivity: Record`)

**Engine behavior:** a Basic join can combine a reference-table `distinct` operation, membership checks, and group-order checks. The joined evaluation preserves left-row origins, while matched right-side values are available to adopted operands and output variables.

## Runnable joined study day

An EX date of January 6 is Study Day 5 relative to DM's January 2 reference date. Both definitions report the submitted day of 6 alongside the calculated day of 5.

```python
import pyarrow as pa
from core_rs import BasicMatch, BooleanLogic, Operator, Rule, Scope, evaluate_rule
from core_rs import operations as ops

tables = [
    pa.table({"USUBJID": ["A"], "EXDTC": ["2020-01-06"], "EXDY": [6]})
      .replace_schema_metadata({"name": "EX", "domain": "EX"}),
    pa.table({"USUBJID": ["A"], "RFSTDTC": ["2020-01-02"]})
      .replace_schema_metadata({"name": "DM", "domain": "DM"}),
]
yaml = """\
Core: {Id: STUDY-DAY-EXAMPLE, Status: Draft, Version: '1'}
Description: Compare submitted and computed Study Day.
Executability: Fully Executable
Authorities: [{Organization: Example}]
Rule Type: Record Data
Sensitivity: Record
Scope: {Classes: {Include: [ALL]}, Domains: {Include: [EX]}}
Match Datasets: [{Name: DM, Keys: [USUBJID]}]
Operations: [{id: $day, operator: dy, name: --DTC}]
Check:
  all: [{name: --DY, operator: not_equal_to, value: $day}]
Outcome: {Message: Incorrect Study Day, Output Variables: [--DY, $day]}
"""
rule = Rule.record_data(
    check=BooleanLogic.all([Operator.not_equal_to("--DY", column="$day")]),
    message="Incorrect Study Day",
    sensitivity="record",
    scope=Scope(classes_include=["ALL"], domains_include=["EX"]),
    basic_match=BasicMatch("DM", [("USUBJID", "USUBJID")], join="inner"),
    operations=[ops.dy("$day", name="--DTC")],
    output_variables=["--DY", "$day"],
)
from_yaml = evaluate_rule(yaml, tables).reports
from_code = rule.evaluate(tables).reports
assert [entry.to_dict() for entry in from_yaml] == [entry.to_dict() for entry in from_code]
assert from_yaml[0].findings[0].values == {"EXDY": 6, "$day": 5}
assert from_yaml[1].outcome == "skip"
```

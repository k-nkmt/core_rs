# Rule Types

> Rule Types determine how the engine builds the dataset that rule conditions are evaluated against. Each Rule Type produces a different dataset structure by controlling which data sources are included (submission contents, Define-XML, CDISC Library, or combinations thereof) and at what grain (record, variable, dataset, or value level) you want to check data. Selecting the correct Rule Type is essential — it determines which columns are available to reference in rule conditions.

**Engine behavior:** each rule type determines which data the Check evaluates, such as submitted rows, dataset inventory, variable metadata, or individual cells. Unsupported rule types and unsupported combinations report `unsupported`.

For Library-based rule types, the engine uses the Library IG identified by the dataset's Define-XML `ItemGroupDef` (`def:StandardOID`) when that IG is registered. Otherwise, it uses the default library.

## Record Data

#### Columns

> Columns are the columns within the original dataset

#### Rule Macro

> Checks record-level data values sourced directly from submission dataset contents.

#### Example

> ```yaml
> all:
>   - name: --SCAT
>     operator: non_empty
>   - name: --SCAT
>     operator: equal_to
>     value: --CAT
> ```

**Engine behavior:** row checks evaluate the submitted table, with `--NAME` expanded against the target domain in check operands and outputs. At `Sensitivity: Study`, evaluation is submission-wide and admits only row-independent operation and check shapes.

**Example**

```{case} rule_type.record_data
```

## Domain Presence Check

#### Columns

> Single row contains a column for each domain and the value of that column is the domain's file name
>
> | AE     | EC     |
> | ------ | ------ |
> | ae.xpt | ec.xpt |

#### Rule Macro

> Checks which dataset files are physically present in the submission contents. Each column represents one domain that exists in the submission, holding the filename as its value.

#### Example

> ```yaml
> all:
>   - name: PP
>     operator: exists
>   - name: PC
>     operator: not_exists
> ```

**Engine behavior:** presence is decided from the submitted dataset inventory, not from table rows. Domain `exists`/`not_exists` leaves and the adopted Boolean `variable_exists` operation form are supported.

**Example**

```{case} rule_type.domain_presence_check.pp_pc
```

## Domain Presence Check against Define XML

#### Columns

> One row per dataset defined in Define-XML:
>
> - `domain` - The domain if the dataset exists, null otherwise
> - `filename` - The file name if dataset exists, null otherwise
> - `define_dataset_name`
> - `define_dataset_label`
> - `define_dataset_location`
> - `define_dataset_domain`
> - `define_dataset_class`
> - `define_dataset_structure`
> - `define_dataset_is_non_standard`
> - `define_dataset_has_no_data`
> - `define_dataset_key_sequence`
> - `define_dataset_variables`

#### Rule Macro

> Reconciles dataset file presence in the submission against Define-XML dataset declarations. Each row represents one dataset defined in Define-XML, with the corresponding submission filename joined if the file exists.

#### Example

> Check if SE domain is defined in Define-XML without HasNoData="Yes" but the dataset file doesn't exist:
>
> ```yaml
> all:
>   - name: define_dataset_name
>     operator: equal_to
>     value: "SE"
>   - name: define_dataset_has_no_data
>     operator: equal_to
>     value: False
>   - name: filename
>     operator: not_exists
> ```

**Engine behavior:** this is a submission-wide presence evaluation joining Define-XML dataset declarations to the submitted inventory. Dataset resolution uses `itemGroupOID` before a case-insensitive dataset-name match; table bodies are not needed for presence itself.

## Dataset Metadata Check

#### Columns

> - `dataset_label`
> - `dataset_location`
> - `dataset_name`
> - `dataset_size`

#### Rule Macro

> Pairs dataset metadata sourced from the submission contents.

#### Example

> ```yaml
> - name: dataset_name
>   operator: longer_than
>   value: 6
> ```

**Engine behavior:** the projected row uses declared dataset metadata rather than record contents. `Sensitivity: Dataset` is the normal form; the limited record-sensitivity form is the documented `dataset_names` shape.

## Dataset Contents Check against Define XML

#### Columns

> Columns are the columns within the original dataset along with the following columns:
>
> - `dataset_label`
> - `dataset_location`
> - `dataset_name`
> - `dataset_size`
> - `dataset_domain`
> - `define_dataset_class`
> - `define_dataset_domain`
> - `define_dataset_has_no_data`
> - `define_dataset_is_non_standard`
> - `define_dataset_key_sequence`
> - `define_dataset_label`
> - `define_dataset_location`
> - `define_dataset_name`
> - `define_dataset_structure`
> - `define_dataset_variables`
> - `define_dataset_variable_order`

**Engine behavior:** record sensitivity projects the Define key sequence and whether the row key is unique; dataset sensitivity covers the adopted custom/non-standard domain attribute checks. Upstream repeats this section without a complete rule macro, so the implemented columns and check shapes are the authoritative subset here.

## Variable Metadata Check

#### Columns

> - `variable_name`
> - `variable_order_number`
> - `variable_label`
> - `variable_size`
> - `variable_data_type`
> - `variable_format`
> - `variable_max_size` (if needed by the rule)

#### Rule Macro

> Checks variable-level metadata sourced from the submission dataset contents.

#### Example

> ```yaml
> - name: variable_label
>   operator: longer_than
>   value: 40
> ```

**Engine behavior:** the projection contains one row per submitted Arrow field with its name, 1-based order, and field `label` metadata. The table body is never loaded for the projection itself.

**Example**

```python
import pyarrow as pa
from core_rs import BooleanLogic, Operator, Rule

schema = pa.schema([
    pa.field("AETERM", pa.string(), metadata={"label": "A" * 40}),
    pa.field("AEMODIFY", pa.string(), metadata={"label": "B" * 41}),
])
table = pa.Table.from_batches([], schema=schema)
rule = Rule.variable_metadata(
    check=BooleanLogic.all([Operator.longer_than("variable_label", 40)]),
    message="The variable label exceeds 40 characters.",
    sensitivity="record",
    output_variables=["variable_label"],
)
(report,) = rule.evaluate([table]).reports
(finding,) = report.findings
assert (finding.variable_name, finding.variable_order_number) == ("AEMODIFY", 2)
assert dict(finding.values) == {"variable_label": "B" * 41}
```

## Variable Metadata Check against Define XML

#### Columns

> - `variable_name`
> - `variable_order_number`
> - `variable_label`
> - `variable_size`
> - `variable_data_type`
> - `define_variable_name`
> - `define_variable_label`
> - `define_variable_data_type`
> - `define_variable_is_collected`
> - `define_variable_role`
> - `define_variable_size`
> - `define_variable_ccode`
> - `define_variable_format`
> - `define_variable_allowed_terms`
> - `define_variable_origin_type`
> - `define_variable_has_no_data`
> - `define_variable_order_number`
> - `define_variable_length`
> - `define_variable_has_codelist`
> - `define_variable_codelist_coded_values`
> - `define_variable_codelist_coded_codes`
> - `define_variable_mandatory`
> - `define_variable_has_comment`
> - `define_variable_has_method`

#### Rule Macro

> Combines variable-level metadata from submission dataset contents against the matching variable definitions in Define-XML.

#### Example

> ```yaml
> - name: variable_name
>   operator: not_equal_to
>   value: define_variable_name
> ```

**Engine behavior:** submitted schema rows are left-joined to the dataset's resolved `ItemGroupDef`. Variables without a same-named `ItemDef` keep null Define attributes, and the dataset body is not loaded for the projection itself.

## Variable Metadata Check against Library Metadata

#### Columns

> - `variable_name`
> - `variable_order_number`
> - `variable_label`
> - `variable_size`
> - `variable_data_type`
> - `variable_format`
> - `variable_has_empty_values`
> - `library_variable_name`
> - `library_variable_role`
> - `library_variable_label`
> - `library_variable_core`
> - `library_variable_order_number`
> - `library_variable_data_type`
> - `library_variable_ccode`

#### Rule Macro

> Combines variable-level metadata from submission dataset contents against the corresponding CDISC Library standard variable metadata.

**Engine behavior:** submitted schema rows resolve through the loaded IG/model Library, including class and `--` wildcard fallback rules. Missing library counterparts provide null attributes to the Check.

#### Runnable Library label comparison

The example compares submitted variable labels with explicitly loaded Library metadata.

```python
import json
import pyarrow as pa
from core_rs import (
    BooleanLogic, LibraryMetadata, Operator, ReferenceData, Rule,
    evaluate_rule,
)

library = LibraryMetadata.from_json("sdtmig", "3.4", json.dumps({
    "version": "3.4",
    "classes": [{"name": "Interventions", "ordinal": 1, "datasets": [{
        "name": "EC", "ordinal": 1, "datasetVariables": [{
            "name": "ECROUTE", "ordinal": 1,
            "label": "Route of Administration",
        }],
    }]}],
}))
schema = pa.schema(
    [pa.field("ECROUTE", pa.string(), metadata={b"label": b"Route"})],
    metadata={b"domain": b"EC"},
)
table = pa.Table.from_arrays([pa.array(["ORAL"])], schema=schema)
references = ReferenceData(library=library)
check = Operator.not_equal_to(
    "variable_label", column="library_variable_label"
)
assert check.collect_library_variables(
    schema, domain="EC", library=library
).to_pylist() == ["fail"]
rule = Rule.variable_metadata_against_library(
    check=BooleanLogic.all([check]),
    message="Submitted label differs",
    sensitivity="dataset",
    output_variables=[
        "variable_name", "variable_label", "library_variable_label"
    ],
    rule_id="SPEC-EXAMPLE",
)
yaml = """
Core: {Id: SPEC-EXAMPLE, Version: '1', Status: Draft}
Description: Compare submitted and standard variable labels.
Authorities: [{Organization: Example}]
Executability: Fully Executable
Rule Type: Variable Metadata Check against Library Metadata
Sensitivity: Dataset
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Check:
  all:
    - {name: variable_label, operator: not_equal_to, value: library_variable_label}
Outcome:
  Message: Submitted label differs
  Output Variables: [variable_name, variable_label, library_variable_label]
"""
expected = rule.evaluate([table], references=references)
assert expected.to_dict() == evaluate_rule(
    yaml, [table], references=references
).to_dict()
(report,) = expected.reports
assert (report.status, report.outcome) == ("succeeded", "fail")
(finding,) = report.findings
(variable_finding,) = finding.variable_findings
assert dict(variable_finding.values) == {
    "variable_name": "ECROUTE",
    "variable_label": "Route",
    "library_variable_label": "Route of Administration",
}
```

## Variable Metadata Check against Define XML and Library Metadata

#### Columns

> - `variable_name`
> - `variable_label`
> - `variable_size`
> - `variable_order_number`
> - `variable_data_type`
> - `define_variable_name`
> - `define_variable_label`
> - `define_variable_data_type`
> - `define_variable_is_collected`
> - `define_variable_role`
> - `define_variable_size`
> - `define_variable_ccode`
> - `define_variable_format`
> - `define_variable_allowed_terms`
> - `define_variable_origin_type`
> - `define_variable_has_no_data`
> - `define_variable_order_number`
> - `define_variable_length`
> - `define_variable_has_codelist`
> - `define_variable_codelist_coded_values`
> - `define_variable_codelist_coded_codes`
> - `define_variable_mandatory`
> - `define_variable_has_comment`
> - `define_variable_has_method`
> - `library_variable_name`
> - `library_variable_role`
> - `library_variable_label`
> - `library_variable_core`
> - `library_variable_order_number`
> - `library_variable_data_type`
> - `library_variable_ccode`
> - `variable_has_empty_values`

#### Rule Macro

> Combines variable-level metadata from submission dataset contents against both Define-XML variable metadata and CDISC Library standard variable metadata simultaneously.

**Engine behavior:** upstream spells this rule type `Variables Metadata Check ...`; the implemented spelling is the singular `Variable Metadata Check ...` shown here. The projection is the submitted-or-expected union of variable rows joined to both Define XML and Library metadata.

## Define Item Metadata Check

#### Columns

> - `define_variable_name`
> - `define_variable_label`
> - `define_variable_data_type`
> - `define_variable_role`
> - `define_variable_size`
> - `define_variable_ccode`
> - `define_variable_format`
> - `define_variable_allowed_terms`
> - `define_variable_origin_type`
> - `define_variable_is_collected`
> - `define_variable_has_no_data`
> - `define_variable_order_number`
> - `define_variable_has_codelist`
> - `define_variable_codelist_coded_values`
> - `define_variable_codelist_coded_values`
> - `define_variable_has_comment`
> - `define_variable_has_method`

#### Rule Macro

> Pairs record-level data values from the submission datasets with dataset metadata and Define-XML dataset-level (ItemGroup) metadata broadcast across every row. Each row represents one record from the original dataset, preserving all original columns, with the dataset's metadata and Define-XML dataset metadata repeated on each row.

**Engine behavior:** the projection is the resolved `ItemGroupDef`'s `ItemRef` list, schema-only unless an operation explicitly reads a table. Findings use the Define variable name and 1-based `ItemRef` position.

## Define Item Metadata Check against Library Metadata

#### Columns

> - `define_variable_name`
> - `define_variable_label`
> - `define_variable_data_type`
> - `define_variable_role`
> - `define_variable_size`
> - `define_variable_ccode`
> - `define_variable_format`
> - `define_variable_allowed_terms`
> - `define_variable_origin_type`
> - `define_variable_is_collected`
> - `define_variable_has_no_data`
> - `define_variable_order_number`
> - `define_variable_has_codelist`
> - `define_variable_codelist_coded_values`
> - `define_variable_codelist_coded_codes`
> - `define_variable_mandatory`
> - `define_variable_has_comment`
> - `define_variable_has_method`
> - `library_variable_name`
> - `library_variable_order_number`
> - `library_variable_label`
> - `library_variable_data_type`
> - `library_variable_role`
> - `library_variable_core`
> - `library_variable_has_codelist`
> - `library_variable_ccode`

#### Rule Macro

> Checks variable-level metadata, codelists, and codelist terms from Define-XML against the corresponding standard variable definitions from the CDISC Library.

**Engine behavior:** Define `ItemRef` entries are joined to Library variable and controlled-terminology metadata. Scalar and compatible list operations are supported, while grouped or row-aligned results are unsupported in this metadata rule type.

## Value Check against Define XML Variable

#### Columns

> - `row_number`
> - `variable_name`
> - `variable_value`
> - `define_variable_name`
> - `define_variable_label`
> - `define_variable_data_type`
> - `define_variable_`...

#### Rule Macro

> Checks individual cell values from submission dataset contents pivoted to a long format, with the matching Define-XML variable-level metadata joined to each row.

#### Example

> ```yaml
> all:
>   - name: define_variable_ccode
>     operator: empty
>   - name: variable_value
>     operator: non_empty
>   - name: define_variable_has_codelist
>     operator: equal_to
>     value: true
>   - name: variable_value
>     operator: is_not_contained_by
>     value: define_variable_codelist_coded_values
> ```

**Engine behavior:** the row space is one row per cell of the submitted dataset variables, with `variable_name`, `variable_value`, and `row_number`. `Sensitivity` is fixed to `Record`, and Define attributes are consumed through typed scalar operations or outputs rather than projected as one wide column set.

The example compares the literal `"False"`, while preserving the Boolean `False` in the output.

**Example**

```python
import pyarrow as pa
from core_rs import BooleanLogic, DefineMetadata, Operator, ReferenceData, Rule
from core_rs import operations as ops

define = DefineMetadata.from_xml("""
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3"
     xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.1.0">
    <ItemGroupDef OID="IG.AE" Name="AE"><ItemRef ItemOID="IT.AEDUR"/></ItemGroupDef>
    <ItemDef OID="IT.AEDUR" Name="AEDUR"><def:Origin Type="Derived"/></ItemDef>
  </MetaDataVersion></Study>
</ODM>
""")
table = pa.table({"AEDUR": ["P1DT2H"]}).replace_schema_metadata(
    {"name": "AE", "domain": "AE"}
)
rule = Rule.value_against_define_variable(
    check=BooleanLogic.all([
        Operator.suffix_equal_to("variable_name", 3, value="DUR"),
        Operator.non_empty("variable_value"),
        Operator.equal_to("$dur_collected", value=pa.scalar("False")),
    ]),
    message="A recorded duration is not marked Collected.",
    operations=[ops.define_variable_metadata(
        "$dur_collected", name="--DUR", attribute_name="define_variable_is_collected"
    )],
    output_variables=["variable_value", "define_variable_is_collected"],
)
(report,) = rule.evaluate([table], references=ReferenceData(define=define)).reports
(finding,) = report.findings
assert (finding.row_number, finding.variable_name) == (1, "AEDUR")
assert dict(finding.values) == {
    "variable_value": "P1DT2H",
    "define_variable_is_collected": False,
}
assert finding.values["define_variable_is_collected"] is False
```

## Value Check against Library Metadata

#### Columns

> - `row_number`
> - `variable_name`
> - `variable_value`
> - `library_variable__links`
> - `library_variable_core`
> - `library_variable_description`
> - `library_variable_label`
> - `library_variable_name`
> - `library_variable_ordinal`
> - `library_variable_role`
> - `library_variable_simpleDatatype`
> - `library_variable_ccode`
> - `library_variable_has_codelist`
> - `library_variable_valueList`
> - `library_variable_definition`
> - `library_variable_notes`
> - `library_variable_variableCcode`
> - `library_variable_examples`
> - `library_variable_usageRestrictions`
> - `library_variable_describedValueDomain`

#### Rule Macro

> Checks individual cell values from submission dataset contents pivoted to a long format, with the matching Library Metadata joined to each row.

#### Example

> ```yaml
> all:
>   - name: variable_value
>     operator: non_empty
>   - name: library_variable_has_codelist
>     operator: equal_to
>     value: true
> ```

**Engine behavior:** cells of CT-linked variables are checked against controlled terms resolved through Library and CT references. `Sensitivity` is fixed to `Record`; unlinked or ambiguously linked variables cannot satisfy the codelist conjunction.

## Value Check with Dataset Metadata

#### Columns

> - `row_number`
> - `variable_name`
> - `variable_value`
> - `dataset_label`
> - `dataset_location`
> - `dataset_name`
> - `dataset_size`

#### Rule Macro

> Checks individual cell values from submission dataset contents pivoted to a long format, with dataset-level metadata attached to each row.

#### Example

> ```yaml
> all:
>   - name: variable_name
>     operator: starts_with
>     value: "DM"
>   - name: dataset_name
>     operator: not_equal_to
>     value: "DM"
> ```

**Engine behavior:** schema-metadata leaves choose which fields to scan, then value leaves evaluate each selected cell. Selector subtrees are identified by the columns they reference (`variable_name` and `dataset_name`) rather than by a fixed operator whitelist, so Boolean combinations and operation-produced scalar or text-list operands compose as long as the operation is independent of row positions. Indeterminate selector results retain three-valued `all`/`any`/`not` semantics. At `Dataset` sensitivity all selected fields are scanned independently and one finding merges distinct failing rows in original row order, while output contributions remain whole-column values in schema-field order. Fields outside the selector are never scanned, and a zero-field selection skips rather than failing trivially.

## Value Check with Variable Metadata

#### Columns

> - `row_number`
> - `variable_name`
> - `variable_value`
> - `variable_order_number`
> - `variable_label`
> - `variable_size`
> - `variable_data_type`
> - `variable_format`
> - `variable_value_length`

#### Rule Macro

> Checks individual cell values from submission dataset contents pivoted to a long format, with variable-level metadata from the submission dataset attached to each row.

#### Example

> ```yaml
> all:
>   - name: variable_data_type
>     operator: equal_to
>     value: char
>   - name: variable_value
>     operator: longer_than
>     value: 200
> ```

**Engine behavior:** schema-metadata leaves over `variable_name`, `variable_data_type`, and `variable_length` select submitted fields, with arbitrary admitted Boolean/operator composition, and the value leaves evaluate their cells or per-variable lengths. Scalar/set operation results can feed either side; row-position-dependent operations remain outside this fixed metadata rowspace. `Record` and the documented variable-length `Group` shape are implemented; `Dataset` sensitivity is unsupported.

## Global Value Check with Variable Metadata

**Engine behavior:** folds per-dataset variable-length summaries into submission-global keyed aggregates and reports grouped per-variable results.

## Value Check against Define XML VLM

#### Columns

> - `row_number`
> - `variable_name`
> - `variable_value`
> - `define_vlm_name`
> - `define_vlm_label`
> - `define_vlm_data_type`
> - `define_vlm_is_collected`
> - `define_vlm_role`
> - `define_vlm_size`
> - `define_vlm_ccode`
> - `define_vlm_format`
> - `define_vlm_allowed_terms`
> - `define_vlm_origin_type`
> - `define_vlm_has_no_data`
> - `define_vlm_order_number`
> - `define_vlm_length`
> - `define_vlm_has_codelist`
> - `define_vlm_codelist_coded_values`
> - `define_vlm_mandatory`
> - `define_variable_name`
> - `type_check`
> - `length_check`
> - `variable_value_length`

#### Rule Macro

> Checks individual cell values from submission dataset contents pivoted to a long format, with the matching Define-XML Value Level Metadata (VLM) joined to each row. Only rows where VLM exists for that variable are produced — records without matching VLM are excluded.

#### Example

> ```yaml
> all:
>   - name: define_vlm_ccode
>     operator: empty
>   - name: variable_value
>     operator: non_empty
>   - name: define_vlm_has_codelist
>     operator: equal_to
>     value: true
>   - name: variable_value
>     operator: is_not_contained_by
>     value: define_vlm_codelist_coded_values
> ```
>
> ```yaml
> all:
>   - name: variable_value
>     operator: empty
>   - name: define_vlm_mandatory
>     operator: equal_to
>     value: Yes
> ```

**Engine behavior:** the selected variable's first value list supplies the rows to check, with only `EQ` and `IN` where-clause comparators adopted. `Sensitivity` is fixed to `Record`; operations, joins, and `$id` outputs are unsupported.

## STF Metadata Check

**Engine behavior:** projects `file_tag_name` rows from the supplied STF document and evaluates once per submission at `Study` sensitivity.

#### Runnable Study file-tag check

The document supplies the SDTM dataset tag but not the Define tag. Even without submitted tables, those two facts and the absence of an STF document are distinguishable.

```python
from core_rs import ReferenceData, StfMetadata, evaluate_rule

stf = StfMetadata.from_xml("""\
<ectd:study xmlns:ectd="http://www.ich.org/ectd">
  <study-identifier><study-id>EXAMPLE-1</study-id></study-identifier>
  <study-document>
    <doc-content><file-tag name="data-tabulation-dataset-sdtm"/></doc-content>
  </study-document>
</ectd:study>
""")
yaml = """\
Core: {Id: FILE-TAGS-EXAMPLE, Status: Draft, Version: '1'}
Description: Require both submission file tags.
Executability: Fully Executable
Authorities: [{Organization: Example}]
Rule Type: STF Metadata Check
Sensitivity: Study
Scope: {Classes: {Include: [ALL]}, Domains: {Include: [ALL]}}
Check:
  any:
    - name: file_tag_name
      operator: not_contains_all
      value_is_literal: true
      value: [data-tabulation-dataset-sdtm]
    - name: file_tag_name
      operator: not_contains_all
      value_is_literal: true
      value: [data-tabulation-data-definition]
Outcome: {Message: Missing STF file tag, Output Variables: [study_id]}
"""
result = evaluate_rule(yaml, [], references=ReferenceData(stf=stf))
assert result.reports == ()
assert result.study.outcome == "fail"
assert result.study.finding.reason.tags == ("data-tabulation-data-definition",)
assert result.study.finding.values["study_id"]["value"] == "EXAMPLE-1"
without_stf = evaluate_rule(yaml, []).study
assert (without_stf.status, without_stf.diagnostic.code) == ("incomplete", "missing_reference")
```

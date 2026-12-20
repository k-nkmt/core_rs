# External dictionary operators

> External dictionaries provide standardized terminology and coding systems for medical terms, drugs, and laboratory tests. This guide covers how to integrate and validate external dictionaries in both the Command Line Interface (CLI).

## Supported Dictionaries

> - **MedDRA**: Medical terminology for regulatory activities
> - **WHODrug**: Global drug reference dictionary
> - **LOINC**: Laboratory test terminology
> - **MEDRT**: Medication Reference Terminology
> - **UNII**: Unique Ingredient Identifier
> - **SNOMED CT**: Clinical healthcare terminology

**Engine behavior:** the engine does not search the filesystem or network. Python callers load explicit filename/content pairs into immutable dictionary objects and pass them through `ReferenceData`; each reference set accepts one dictionary per family.

## Value and code validation

### valid_external_dictionary_value

> Validates dictionary values with optional case sensitivity.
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

### valid_external_dictionary_code

> Validates dictionary codes.
>
> ```yaml
> Operations:
>   - operator: valid_external_dictionary_code
>     name: --COD
>     id: $is_valid_cod_code
>     external_dictionary_type: meddra
>     dictionary_term_type: PT
> ```

**Engine behavior:** the following checks perform direct column lookups. Positive checks fail on a match and negative checks fail on a non-match, codes compare as text, and MedDRA integer-valued numeric codes are also accepted.

| Family | Supported Check operators |
| --- | --- |
| UNII | `is_not_valid_unii_code_reference`, `is_not_valid_unii_term_reference` |
| MEDRT | `is_not_valid_medrt_code_reference`, `is_not_valid_medrt_term_reference` |
| SNOMED CT | `is_not_valid_snomed_code_reference`, `is_not_valid_snomed_term_reference` |
| MedDRA | `is_not_valid_meddra_code_reference`, `is_not_valid_meddra_term_reference` |
| WHODrug | `is_not_valid_whodrug_code_reference`, `is_not_valid_whodrug_term_reference`, `is_not_valid_whodrug_level_reference` |
| LOINC | `is_valid_loinc_code_reference`, `is_not_valid_loinc_code_reference` |

`filter_attribute` and `filter_value` are used together for the adopted MedDRA `term_type` and LOINC `status`/`version` filters. Terms compare against the dictionary's comma- and semicolon-separated candidates without trimming the submitted text.

### Example: UNII code lookup

```python
import pyarrow as pa
from core_rs import ExternalDictionary, Operator, ReferenceData

unii = ExternalDictionary.from_files("unii", [
    ("UNII_Records_10Apr2026.txt", "UNII\tPreferred Term\n0001\tALPHA; BETA\n"),
])
references = ReferenceData(external_dictionaries=[unii])
check = Operator.external_dictionary(
    "TSVALCD", operator="is_not_valid_unii_code_reference"
)
table = pa.table({"TSVALCD": ["0001", "1", None]})
assert check.collect(table, references=references).to_pylist() == ["pass", "fail", "fail"]
```

## Dictionary release validation

### valid_define_external_dictionary_version

> Validates dictionary versions against define.xml specifications.
>
> ```yaml
> Operations:
>   - operator: valid_define_external_dictionary_version
>     id: $is_valid_loinc_version
>     external_dictionary_type: loinc
> ```

**Engine behavior:** `is_not_latest_available_external_dictionary_version` compares a study-start date with the MedDRA release calendar without loading a dictionary. The version operand may be fixed, a column, or a rule operation reference.

### Example: MedDRA release date

```python
import pyarrow as pa
from core_rs import Operator

check = Operator.is_not_latest_available_external_dictionary_version(
    "TSVAL", version="29.0"
)
table = pa.table({"TSVAL": ["2026-02-28", "2026-03-01", None]})
assert check.collect(table).to_pylist() == ["fail", "pass", "fail"]
```

## MedDRA and WHODrug reference families

### valid_meddra_code_references

> Validates MedDRA codes across all levels:
>
> - `--SOCCD` (System Organ Class Code)
> - `--HLGTCD` (High Level Group Term Code)
> - `--HLTCD` (High Level Term Code)
> - `--PTCD` (Preferred Term Code)
> - `--LLTCD` (Lowest Level Term Code)
>
> Example:
>
> ```yaml
> Operations:
>   - id: $is_valid_meddra_codes
>     operator: valid_meddra_code_references
> ```

### valid_meddra_term_references

> Validates terms at each MedDRA level:
>
> - `--SOC` (System Organ Class)
> - `--HLGT` (High Level Group Term)
> - `--HLT` (High Level Term)
> - `--DECOD` (Decoded Term)
> - `--LLT` (Lowest Level Term)
>
> Example:
>
> ```yaml
> Operations:
>   - id: $is_valid_meddra_terms
>     operator: valid_meddra_term_references
> ```

### valid_whodrug_references

> Validates WHODrug terms against the ATC Text (INA) file.
>
> Example:
>
> ```yaml
> Operations:
>   - id: $whodrug_refs_valid
>     operator: valid_whodrug_references
> ```

### valid_whodrug_code_hierarchy

> Validates hierarchical relationships between:
>
> - `--DECOD`
> - `--CLAS`
> - `--CLASCD`
>
> Example:
>
> ```yaml
> Operations:
>   - id: $valid_whodrug_codes
>     operator: whodrug_code_hierarchy
> ```

**Engine behavior:** the adopted lookups are exposed as code/term reference operators for UNII, MEDRT, SNOMED CT, MedDRA, WHODrug, and LOINC. Missing required reference data is `incomplete` in rule evaluation and raises `ValueError` in the direct Python API.

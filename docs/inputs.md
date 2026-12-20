# Inputs and Reference Data

English | [日本語](ja/inputs.md)

CORE Open Rust Engine (core_rs) validates datasets supplied as Apache Arrow tables.

Information such as the dataset class can be provided through Arrow metadata.
If the table itself does not specify the dataset class, it is filled in automatically from the reference data you pass (Define-XML → the Library IG corresponding to the table → the model referenced by that IG).

## Loading files (`read_dataset`)

XPT and Dataset-JSON files can be loaded as Arrow tables with `read_dataset`:

```python
from core_rs import read_dataset

ae = read_dataset("submission/ae.xpt")
lb = read_dataset("submission/lb.json")
```

- Supported formats: XPT v5 (`.xpt`), Dataset-JSON v1.0 / v1.1 JSON (`.json`), Dataset-JSON v1.1 NDJSON (`.ndjson`), and its gzip-compressed form (`.dsjc`)
- Dataset and variable metadata — domain name, dataset name, labels, lengths, and so on — is retained automatically from the file, so loaded tables can be passed straight to `evaluate_rule`.
- Dataset-JSON loading applies `empty_to_null=True` by default: empty strings `""` in string/decimal columns are converted to `null`. Pass `empty_to_null=False` if you need to distinguish empty strings from nulls.
- There are no plans to support reading CSV or XLSX files, because they are prone to data-typing problems. Convert them to XPT or Dataset-JSON first, or build an Arrow table yourself.

## Passing in-memory Arrow tables

Data prepared with pandas, Polars, and the like can be passed after conversion to `pyarrow.Table`:

- If a dataset exists (was submitted) but has zero rows, pass a zero-row table with typed columns.
- Datasets that are not included (not submitted) are simply left out of the list.

### Split datasets and `domain_table`

When the files belonging to one domain are split (for example `lb1.xpt` and `lb2.xpt`), rules that target the domain as a unit evaluate them together as one logical domain. When the tables are passed separately, reported row numbers refer to the original input tables (1-based).

`domain_table` also accepts a list of tables, so tables loaded from split files can be bundled directly. The resulting `DomainTable` can be passed straight to `evaluate_rule`, `Plan.collect`, or `Operations.*`:

```python
import pyarrow as pa
from core_rs import domain_table

lb1 = pa.table({"STUDYID": ["S1"], "USUBJID": ["01"]})
lb2 = pa.table({"STUDYID": ["S1"], "USUBJID": ["02"]})
lb = domain_table([lb1, lb2], domain="LB")

print("rows:", lb.table.num_rows)
input_index, row_number = lb.source_row(2)
print("row 2 is row", row_number, "of input table", input_index + 1)
```

Output:

```text
rows: 2
row 2 is row 1 of input table 2
```

If you pass the combined `[lb]` to `evaluate_rule`, reported row numbers refer to the combined table, and `lb.source_row(row_number)` maps them back to the original inputs. Alternatively, pass `[lb1, lb2]` directly and the engine resolves the source rows automatically.

`domain_table` is also how you attach a domain or dataset class to a table built in memory:

```python
raw_table = pa.table({"LBTEST": ["ALB"], "LBORRES": [4.0]})
lb = domain_table(raw_table, domain="LB", dataset_class="FINDINGS")
```

The returned `DomainTable` can be passed directly to `evaluate_rule`, `Rule.evaluate`, `Plan.collect`, and `Operations.*`. When you need a plain `pyarrow.Table` — to hand to other tools, for example — convert it with `pa.table(lb)` (schema metadata such as the domain is preserved) or access `lb.table`.

## Reference data (`ReferenceData`)

Reference data — Define-XML, Library, CT, external dictionaries, and more — can be bundled and passed through `ReferenceData`:

```python
import pyarrow as pa
from core_rs import ReferenceData, ScopeContext

catalog_table = pa.table({"standard": ["SDTMIG"], "version": ["3.4"]})

refs = ReferenceData(
    tables={"fda_submission_standards": catalog_table},
    scope_context=ScopeContext.tig("sdtm"),
)
```

Each kind of reference data is passed through the following arguments:

| Kind | How to pass it |
| --- | --- |
| Define-XML | `define=DefineMetadata.from_xml(...)` |
| Library | `library=LibraryMetadata.from_json(...)` |
| Additional libraries (per-table IG resolution based on the Define-XML 2.1 `def:StandardOID`) | `additional_libraries=[...]` |
| CDISC CT | `ct_packages=[...]` / `ct_catalog=[...]` / `selected_ct_packages=[...]` |
| External dictionaries | `external_dictionaries=[ExternalDictionary.from_files(...)]` |
| STF | `stf=StfMetadata.from_xml(...)` |
| Scope helper context | `scope_context=ScopeContext.tig(...)` |
| Named reference tables | `tables={"name": pyarrow.Table}` |

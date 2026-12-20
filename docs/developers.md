# Developer Guide

English | [日本語](ja/developers.md)

Detailed information for developers and operators of validation environments: reproducing the test suite, detailed semantics around metadata and missing inputs, Rust documentation, and more.

## Basics

Read `AGENTS.md` first.

## Reproducing the test suite

### Reproducing the CORE v1.0 published-rule regression (621 rules)

To reproduce the published-rule regression under the same conditions, you need the following files and directories:

- `sdtm_rules/` and `dummy_ex_dicts/` from `cdisc-org/core-contributor` (pinned commit `94963e01df448f05bdbbc43a482661d4f30f7dac`)
- Library IG / Model JSON, SDTM CT JSON, and `ct-catalog.json` exported from `cdisc-org/cdisc-rules-engine` (pinned commit `e4d5b7360015fff90a70892a840a6e173f8cc7af`)
- Replacement files correcting known upstream test inputs (`tests/fixtures/published_replacements/` — intended to be managed on a separate branch; fetchable via `--replacements-remote` / `--replacements-branch`)
- Supporting fixtures bundled in this repository (`tests/fixtures/published_ct/`, `tests/fixtures/published_dictionaries/`, `tests/fixtures/published_reference_tables/`)

They can be prepared with `tools/prepare_published_fixtures.py`:

```sh
uv run --no-sync python tools/prepare_published_fixtures.py
```

Example fetching the replacement files from a separate branch:

```sh
uv run --no-sync python tools/prepare_published_fixtures.py \
  --replacements-remote https://github.com/k-nkmt/core-rs-fixtures.git \
  --replacements-branch published-replacements
```

Once prepared, run the regression with:

```sh
uv run --no-sync python tools/check_published_fixtures.py \
  --library-dir upstream/reference-data-verified/library \
  --ct-dir tests/fixtures/published_ct \
  --ct-dir upstream/reference-data-verified/ct \
  --ct-catalog upstream/reference-data-verified/ct-catalog.json \
  --meddra-dir tests/fixtures/published_dictionaries/meddra \
  --whodrug-dir tests/fixtures/published_dictionaries/whodrug \
  --output-dir /tmp/core-rs-published \
  --require-full-match
```

Meanwhile, `cargo test --workspace --locked` runs all Rust tests without any external data. Once the external data and `tests/fixtures/published_replacements/` are in place, the published-fixture-dependent tests previously skipped inside `unittest discover -s tests/python` run automatically as well.

## Detailed input and evaluation semantics

### Table and column metadata keys

To set metadata beyond `domain` and `dataset_class`, use `table.replace_schema_metadata({...})`. Keys and values are `bytes`, and values are UTF-8 strings.

| Metadata key | Meaning |
| --- | --- |
| `name` | Dataset name referenced by joins, dataset-metadata rules, and name-based aggregations |
| `domain` | Domain code used for domain scoping, `--NAME` expansion, domain-presence checks, and use-case decisions |
| `dataset_class` | Dataset class such as `FINDINGS` or `SPECIAL PURPOSE` |
| `subclass` | Dataset subclass matched against `Scope.Subclasses` |
| `data_structure` | Data structure matched against `Scope.Data Structures`, e.g. ADaM `OCCURRENCE DATA STRUCTURE` |
| `file_name` | File name reported and used by related rules |
| `file_size` | Non-negative integer string giving the dataset size in bytes |
| `itemGroupOID` | OID for correspondence with the Define-XML `ItemGroupDef` |
| `dataset_kind` | One of `regular`, `supplemental`, `associated_persons`, `split`, `associated_persons_split` |
| `parent_domain` | Parent domain of a supplemental or split dataset relationship |

Column display labels and lengths are attached to individual Arrow fields:

```python
import pyarrow as pa

field = pa.field(
    "AGE",
    pa.int64(),
    metadata={b"label": b"Age", b"length": b"8"},
)
print(field.metadata)
```

Output:

```text
{b'label': b'Age', b'length': b'8'}
```

| Column metadata key | Name used by rules | Expected value |
| --- | --- | --- |
| `label` | `variable_label` | UTF-8 label string |
| `length` | `variable_length` | Non-negative integer string |

### Internal handling of invalid UTF-8 metadata

For `name`, `domain`, `dataset_class`, `file_name`, `parent_domain`, and column `label`, values that are not valid UTF-8 are ignored as unspecified. For `file_size`, `itemGroupOID`, and `dataset_kind`, malformed values are retained as invalid strings so that missing values can be distinguished from malformed ones. Unknown `dataset_kind` values are invalid.

### Physical split-dataset evaluation triggers and `domain_table` buffer sharing

Evaluation happens per physical file when:

- the rule explicitly targets split files
- a dataset-metadata rule deals with physical file attributes
- an active `extract_metadata` requires file identification
- an exact split-file name such as `DM1` is specified

`domain_table` shares existing Arrow buffers wherever possible. New buffers are created only to fill in columns missing from some split files.

### Numeric comparison type rules

Numeric values may use `int64`, `float32`, `float64`, and the corresponding `decimal128` types. Decimals and integers compare exactly. Decimal and binary floating-point values have distinct types, so they can only be compared when an equality check explicitly enables `type_insensitive` comparison.

### External dictionaries, CT version precedence, and reference table naming

External dictionary kinds are `unii`, `medrt`, `snomed`, `meddra`, `whodrug`, and `loinc`. `files` is a list of `(file_name, contents)` pairs or similar, with contents as `str` or `bytes`. `ScopeContext.tig(substandard)` accepts `"sdtm"`, `"send"`, `"adam"`, and `"cdash"` case-insensitively; use `None` when no substandard applies.

Controlled Terminology version selection follows a fixed precedence: `selected_ct_packages` takes priority over the `ct_packages` of Operations, which in turn takes priority over a fixed `version`. If none are given, the contents of all loaded packages are used. The catalog merely declares published package IDs for operations that examine date validity; it does not supply terminology content.

Reference table names must match `[a-z][a-z0-9_]*`. They are referenced separately from submission datasets and are never among the rule's target datasets. `metadata_mismatch` is reported by the evaluation step concerned when a pre-supplied schema or attributes do not match the actual table.

### Missing-data and edge-case details

- `exists` and `not_exists` test whether a column exists in the first place, so a missing column is not an error — it is the answer to the condition. Related conditions written in the same `all` group as `exists` are not force-evaluated when the column is absent.
- The column for `operator: from_outcome` is input the caller must always compute and supply up front. If the column is missing or has the wrong type, that is an input error, not `skip`: `incomplete` in rule evaluation and `ValueError` in direct checks. Within rules, it is available only for Record Data without Match Datasets, with `Sensitivity` of `record`, `dataset`, or `group`, and in YAML only under `format="custom"`.
- Standalone `Operations.*` execute immediately outside rule evaluation, so missing required columns or type mismatches raise `ValueError`.
- Scope matching itself works even when `domain` or `dataset_class` is unset: the dataset matches no name-specified scope but does match `ALL`. Excluded datasets normally become `skip` with reason `out_of_scope`. When the `domain` needed for `--NAME` column expansion is missing, or when `Scope.Use Case` cannot be decided because `ScopeContext.tig()`'s substandard is unspecified while using TIG, the result is `incomplete`. Note that an unspecified `dataset_class` may still be filled in automatically from the reference data you pass (see [Inputs and Reference Data](inputs.md)).

## Supported scope and limitations

CORE Open Rust Engine (core_rs) implements the verified subset of CDISC Open Rules. The [Specification Reference](spec/index.md) lists the available operators, rule types, operations, and join forms. Treat any feature not covered there as unsupported unless the Python API documentation says otherwise.

### YAML parser limits and rejected syntax

| Limit | Value |
| --- | --- |
| Maximum YAML source size | 256 KiB |
| Maximum YAML nesting | 96 open containers |
| Maximum Boolean group depth | 32 |

The parser rejects the following YAML features:

- anchors and aliases
- merge keys
- explicit tags
- duplicate mapping keys
- non-scalar mapping keys
- multi-document streams

### Rule definition validation and the fixed metadata rowspace

Before reading any tables, the engine checks the YAML syntax and rule definition. Invalid YAML or a definition outside the accepted grammar produces `error` (`invalid_definition`). A recognized but unimplemented feature produces `unsupported` (`unsupported_definition`).

This upfront validation also checks that all required capabilities exist in the fixed metadata rowspace. Disallowed sensitivities, groupings, Operations, check conditions, outputs, or rowspace alignments are detected before data is read.

### Detailed list of unimplemented features

#### Check operands and options

- `$` operand forms used anywhere other than the documented `Operations` positions.
- `value_is_reference` outside the supported child-match `IDVARVAL`/`IDVAR` conditions.
- `round_values` (documented in the upstream guide, but absent from the adopted schema's declared properties; currently rejected as `invalid_definition`).
- `type_insensitive` outside equality comparisons, ordering comparisons (`less_than`, `less_than_or_equal_to`, `greater_than`, `greater_than_or_equal_to`), and substring comparisons (`equals_string_part`, `does_not_equal_string_part`).
- Other condition options outside the supported configurations.
- `filter_value` `$id` reference forms outside the supported LOINC dictionary version filter.
- MedDRA version/date selection beyond the supported forms.

#### Match Datasets

- Child names other than the adopted `SUPP--`, `CO`, and `RELREC`, or mixing child items with other matches.
- `SQAP*` names.
- `Is Relationship` forms outside the supported configurations.
- `Wildcard` against names other than `RELREC` or wildcards other than domains.
- Join types other than the supported forms.
- Multi-item match lists outside the supported combinations.

#### Operations

- `group_aliases` and the `value_is_reference` option for `distinct`.
- `Operations` operators and keys not shown in the verified Operations documentation.
- Combinations of Operations outside the supported rowspaces, sensitivities, rule types, and dependency shapes.
- Some operations and metadata check combinations are supported only via YAML, or are `unsupported` through the programmatic rule constructors.

#### Scope and rule types

- USDM Record Data, JSONata, and JSON Schema Check.
- Domain Presence Checks using sensitivities or conditions beyond domain existence and the supported `variable_exists` `$id` form.
- `Scope.Entities`.
- Some standalone study-level queries do not support binding to the study scope.

#### Reporting formats

- The evaluation core itself (Python/Rust API) provides only typed result objects and their dictionary form.

### Resource budget

Rust has a `Budget` type that governs the bytes used during processing and in results. The default is unlimited, and the current Python interface uses this unlimited default.

## Rust API

The internal API of the Rust crate is documented in rustdoc, generated with `cargo doc --locked --no-deps`.

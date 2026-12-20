# Understanding Scope in Rules

The `Scope` section determines which datasets a rule applies to.

## Classes

> According to the schema, the following classes are available:
> - `ALL`
> - `EVENTS`
> - `FINDINGS`
> - `FINDINGS ABOUT`
> - `INTERVENTIONS`
> - `RELATIONSHIP`
> - `SPECIAL PURPOSE`
> - `STUDY REFERENCE`
> - `TRIAL DESIGN`

**Engine behavior:** `Classes` accepts either `Include` or `Exclude`, not both. `FINDINGS` includes `FINDINGS ABOUT`. An explicit `dataset_class` takes precedence over class information from supplied Define-XML and Library references.

## Domains

> The following domain options are available:
> - Standard domains like `DM`, `AE`, `LB`, etc.
> - Special values like `ALL`, `APRELSUB`, `POOLDEF`, etc.
> - The fixed property keywords: `SUPP--`, `SQ--`, `AP--`, `SPLIT DATASETS`, `AP SPLIT DATASETS`

> Unlike literal domain names (`AE`, `LB`, `APRELSUB`, etc.), the following keywords match against **derived dataset properties** rather than the dataset name itself. See [README.md](https://github.com/cdisc-org/cdisc-open-rules/blob/main/docs/README.md#dataset-metadata-submission-guide) for how each property is derived: for the full definitions these properties are based on.
>
> | Keyword | Matches when | Derived from |
> |---|---|---|
> | `SUPP--` or `SQ--` | Dataset name starts with `SUPP` or `SQ` (interchangeable) | `is_supp` |
> | `AP--` | Dataset is an Associated Persons domain | `is_ap` |
> | `SPLIT DATASETS` | Dataset name differs from its unsplit/parent domain name | `is_split` |
> | `AP SPLIT DATASETS` | Dataset is an AP domain **and** split **and not** a SUPP/SQ dataset | `is_ap AND is_split AND NOT is_supp` |

**Engine behavior:** `Include` and `Exclude` may be combined, with exclusion taking precedence. The fixed property keywords match declared `dataset_kind` metadata rather than inferring properties from names; `SQ--` resolves as the guide's interchangeable spelling of `SUPP--`. `include_split_datasets` controls whether declared split datasets are included or excluded. Missing scope attributes normally make a named selector not match, producing an out-of-scope `skip` rather than an error; `ALL` still matches.

### Example 1: Specific Class and Domain

> ```yaml
> "Scope": {
>     "Classes": {
>         "Include": ["FINDINGS"]
>     },
>     "Domains": {
>         "Include": ["LB"],
>         "include_split_datasets": false
>     }
> }
> ```
> This rule will only apply to the Laboratory domain (LB) within the FINDINGS class.

**Example**

```{case} scope.domains.class_and_domain_both_in_scope
```

### Example 2: Excluding Specific Domains

> ```yaml
> "Scope": {
>     "Classes": {
>         "Include": ["ALL"]
>     },
>     "Domains": {
>         "Include": ["ALL"],
>         "Exclude": ["QS", "CO"],
>         "include_split_datasets": true
>     }
> }
> ```
> This rule will apply to all domains except Questionnaires (QS) and Comments (CO), and will include split datasets.

**Example**

```{case} scope.domains.excluded_domain
```

## Use Case

> The `Use_Case` field in the Scope section plays a significant role in the TIG (Tobacco Implementation Guide) implementation. TIG v1.0 is an integrated Implementation Guide with different Use Case categories that help determine which datasets are relevant for specific validation scenarios.

### Use Case Categories

> TIG v1.0 defines several key Use Case categories:
> - `INDH`: Investigational Health
> - `PROD`: Product Description
> - `NONCLIN`: Non-Clinical
> - `ANALYSIS`: Analysis datasets
>
> When a `Use_Case` is specified in a rule, the validation engine automatically selects the appropriate datasets within scope for that rule based on the specified Use Case. This functionality works similarly to how Class-based scoping identifies relevant datasets.
>
> ```yaml
> "Scope": {
>     "Classes": {
>         "Include": ["ALL"]
>     },
>     "Domains": {
>         "Include": ["ALL"],
>         "include_split_datasets": true
>     },
>     "Use_Case": "INDH"  # Engine will select datasets relevant to INDH
> }
> ```

**Engine behavior:** both `Use Case` and the upstream `Use_Case` spelling are accepted. The selector filters datasets only when a TIG `ScopeContext` is supplied through `ReferenceData`; otherwise it does not narrow the scope.

## Data Structures

> Alternative to Classes/Domains, you can specify data structures:
> - `ALL`
> - `BASIC DATA STRUCTURE`
> - `DEVICE LEVEL ANALYSIS DATASET`
> - `MEDICAL DEVICE BASIC DATA STRUCTURE`
> - `MEDICAL DEVICE OCCURRENCE DATA STRUCTURE`
> - `OCCURRENCE DATA STRUCTURE`
> - `SUBJECT LEVEL ANALYSIS DATASET`
> - `ADAM OTHER`

**Engine behavior:** `Data Structures` matches the declared `data_structure` dataset metadata exactly. It is an alternative primary selector to `Classes`/`Domains`: a scope with `Data Structures` needs no `Classes` key and may still combine `Domains` — the ADaM shape, where for example a rule scoped to `Data Structures: Include: [ALL]` with `Domains: Include: [ALL]` applies to every analysis dataset. Combining `Classes` with `Data Structures` is invalid.

## Subclasses

> Subclasses refine class-based scoping, with values such as `ADVERSE EVENT`, `TIME-TO-EVENT`, `MEDICAL DEVICE TIME-TO-EVENT`, and `NON-COMPARTMENTAL ANALYSIS`.

**Engine behavior:** `Subclasses` accepts `Include` and/or `Exclude`, with exclusion taking precedence, matching the declared `subclass` dataset metadata exactly. It is an adjunct selector that combines with either primary form.

## Datasets

> `Datasets` selects individual datasets by name or by the fixed property keywords.

**Engine behavior:** `Datasets` accepts `Include` and/or `Exclude`, with exclusion taking precedence. Plain entries match the dataset `name` metadata, falling back to its `domain` when no name is declared; the fixed property keywords (`SUPP--`, `SQ--`, `AP--`, `SPLIT DATASETS`, `AP SPLIT DATASETS`) match the declared `dataset_kind` as under `Domains`. It is an adjunct selector that combines with either primary form.

## Dataset or Domain or Item Group

> `Dataset or Domain or Item Group` selects datasets by dataset name, domain, or item group, with an optional `include_split_datasets` flag.

**Engine behavior:** `Dataset or Domain or Item Group` accepts `Include` and/or `Exclude`, with exclusion taking precedence. Plain entries match when the dataset `name`, `domain`, or `itemGroupOID` metadata equals the entry; the fixed property keywords match the declared `dataset_kind`. `include_split_datasets` follows the same semantics as under `Domains`: `true` widens the inclusion by declared split datasets — an empty or absent `Include` then selects only splits — and `false` excludes declared split datasets. It is an adjunct selector that combines with either primary form.

## Entities

**Engine behavior:** `Entities` is recognized but remains `unsupported`; a scope using it is reported rather than silently widened.

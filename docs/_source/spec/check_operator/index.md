# Check operators

The following Check operators are supported by CORE Open Rust Engine (core_rs), grouped as in the upstream specification.

- [Relational operators](relational.md) — equality, ordering, and empty/non-empty value checks.
- [String operators](string.md) — regular-expression, fixed-affix, length, and substring checks.
- [Metadata operators](metadata.md) — column presence checks with `exists` and `not_exists`.
- [Set Membership operators](set-membership.md) — value-list membership checks and whole-table set comparisons.
- [Enumerated column operators](enumerated-columns.md) — checks over a numbered column series.
- [Date operators](date.md) — date comparisons, completeness, validity, duration, and interval checks.
- [External dictionary operators](external-dictionaries.md) — code, term, hierarchy, and dictionary-release lookups.
- [Data Uniqueness & Integrity operators](data-uniqueness-and-integrity.md) — uniqueness, relationship, and repeated-value checks.
- [Data Consistency operators](data-consistency.md) — consistency of values across rows and groups.
- [Adjacent row operators](adjacent-rows.md) — next-record, ordered-group, and strict-sequence checks.

```{toctree}
:hidden:

relational
string
metadata
set-membership
enumerated-columns
date
external-dictionaries
data-uniqueness-and-integrity
data-consistency
adjacent-rows
```

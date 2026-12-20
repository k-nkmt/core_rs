# Specification Reference

This reference compares CORE Open Rust Engine (core_rs) with the upstream CDISC Open Rules specification, covering supported rule forms and differences in behavior.

## Sources

This reference is based on these upstream sources:

- [`cdisc-org/cdisc-open-rules`](https://github.com/cdisc-org/cdisc-open-rules/tree/main/docs)
- [`cdisc-org/cdisc-rules-engine`](https://github.com/cdisc-org/cdisc-rules-engine/tree/main/resources/schema/rule)

## How to read these pages

- **Upstream specification** contains excerpts from the CDISC documentation, with YAML examples highlighted.
- **Engine behavior** describes differences and restrictions.
- **Examples** illustrate verified behavior. Expand the input and result sections to see the sample data and outputs. For API details, see the [Python API Reference](../api/index.md).

## Documents

- [Boolean Logic](boolean_logic.md) — Boolean groups, truth values, and the upstream truth tables.
- [Check Operator](check_operator/index.md) — implemented value, string, metadata, set, date, uniqueness, consistency, ordering, and dictionary checks.
- [Check Parameter](check_parameter.md) — supported check and operation parameters.
- [Match Datasets](match_datasets.md) — non-pivoted joins, left joins, child references, supplemental-qualifier pivots, and RELREC pairing.
- [Operations](operations.md) — aggregation and metadata operations, `$id` references in rules, and the standalone `Operations` API.
- [Rule Type](rule_type.md) — dataset, record, metadata, Define XML, and study-level rule types.
- [Scope](scope.md) — `Classes`, `Domains`, `Use Case`, and `Data Structures` selection.
- [Sensitivity](sensitivity.md) — `Record`, `Dataset`, `Group`, and `Study` reporting granularity.

```{toctree}
:hidden:

boolean_logic
check_operator/index
check_parameter
match_datasets
operations
rule_type
scope
sensitivity
```

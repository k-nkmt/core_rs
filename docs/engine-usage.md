# Using the engine from Python

English | [日本語](ja/engine-usage.md)

CORE Open Rust Engine (core_rs) executes CDISC Open Rules YAML and provides validation components that can be used individually or combined. It is implemented in Rust and distributed as a standalone CLI application and as a Python library for use as an engine.

Names and parameters such as `Operator`, `BooleanLogic`, `Operations`, `Rule`, `Scope`, and `Sensitivity` follow the CDISC Open Rules specification.
For details of each specification, see the official CDISC documentation or the [Specification Reference](spec/index.md), which includes runnable examples based on the specification.
For Python argument details, see the [Python API Reference](api/index.md).

## Choosing the right entry point

| Goal | Use |
| --- | --- |
| Evaluate custom logic defined in YAML | Simplified custom YAML (`format="custom"`) |
| Evaluate a single table directly | `Plan.collect` / `Operations.*` |
| Combine and reuse rules and aggregations | `Rule` + `Operator` + `BooleanLogic` + `core_rs.operations` |
| Use verdict columns computed by your own logic | External verdict columns (`from_outcome`) |

## Simplified custom YAML rules (`format="custom"`)

When you want to validate with `evaluate_rule` but without writing all the CDISC rule header fields (`Core`, `Authorities`, and so on), use `format="custom"`. The minimum required is `Check` and `Outcome.Message`:

```python
import pyarrow as pa
from core_rs import evaluate_rule

custom_yaml = """\
Check:
  all:
    - {name: AGE, operator: greater_than, value: 18}
Outcome:
  Message: AGE is greater than 18
  Output Variables: [AGE]
"""

table = pa.table({"AGE": [17, 19]})
result = evaluate_rule(custom_yaml, [table], format="custom")
report = result.reports[0]

print("outcome:", report.outcome)
print("failing row:", report.findings[0].row_number)
print("output values:", report.findings[0].values)
```

Output:

```text
outcome: fail
failing row: 2
output values: {'AGE': 19}
```

## Direct single-table checks

Without building a rule, you can simply check whether each row of a table satisfies the conditions.
The result is readable as a per-row list of `"pass"` / `"fail"` / `"skip"`:

```python
import pyarrow as pa
from core_rs import BooleanLogic, Operator

table = pa.table({
    "IDVAR": ["VISIT", "OTHER"],
    "VISIT": ["SCREENING", "OTHER"],
})

check = BooleanLogic.all([
    Operator.equal_to("IDVAR", value=pa.scalar("VISIT")),
    Operator.not_equal_to("IDVAR", column="VISIT"),
])
outcomes = check.collect(table)

print(outcomes.to_pylist())
```

Output:

```text
['fail', 'pass']
```

## Building rules in Python

With `Rule`, you can build reusable rules without writing YAML.
If you do not need to restrict the rule's scope, both `domain_table` and `Scope` can be omitted and plain tables passed directly:

```python
import pyarrow as pa
from core_rs import BooleanLogic, Operator, Rule, Scope, domain_table

raw_table = pa.table({"FLAG": [0, 1]})
table = domain_table(raw_table, domain="LB")

rule = Rule.record_data(
    check=BooleanLogic.all([
        Operator.equal_to("FLAG", value=pa.scalar(1)),
    ]),
    message="FLAG is 1",
    sensitivity="record",
    output_variables=["FLAG"],
    scope=Scope(domains_include=["LB"]),
)
report = rule.evaluate([table]).reports[0]

print("outcome:", report.outcome)
print("failing row:", report.findings[0].row_number)
print("output values:", report.findings[0].values)
```

Output:

```text
outcome: fail
failing row: 2
output values: {'FLAG': 1}
```

## Using and declaring Operations

There are two ways to use operations:

| Style | Purpose |
| --- | --- |
| `Operations.*` | Aggregate one table immediately and receive a Python value |
| `core_rs.operations.*` | Declare aggregations to use inside a rule |

To keep the two apart, we recommend aliasing the rule-declaration module with `from core_rs import operations as ops`:

```python
import pyarrow as pa
from core_rs import BooleanLogic, Operations, Operator, Rule
from core_rs import operations as ops

ts_table = pa.table({"TSGRPID": ["A", "A", "B"]})

# Run immediately, without building a rule
print("standalone aggregate:", Operations.record_count(ts_table))

# Declare aggregations for use inside a rule
total = ops.record_count("$total")
duplicates = ops.record_count("$dup", group="TSGRPID")
rule = Rule.record_data(
    check=BooleanLogic.all([
        Operator.greater_than(duplicates, value=pa.scalar(1)),
    ]),
    message="duplicate group",
    sensitivity="record",
    output_variables=["TSGRPID", total, duplicates],
    operations=[total, duplicates],
)
(report,) = rule.evaluate([ts_table]).reports

print("rule outcome:", report.outcome)
print("failing rows:", [finding.row_number for finding in report.findings])
print("first finding values:", report.findings[0].values)
```

Output:

```text
standalone aggregate: 3
rule outcome: fail
failing rows: [1, 2]
first finding values: {'TSGRPID': 'A', '$total': 3, '$dup': 2}
```

## Incorporating external verdicts (`from_outcome`)

With `operator: from_outcome`, checks can use per-row verdicts computed by existing analysis code, such as pandas or Polars. Two representations are supported:

- `Utf8` / `LargeUtf8`: `"pass"`, `"fail"`, `"skip"`
- `Int64`: `pass` is `0`, `fail` is `1`, `skip` is null

```python
import pyarrow as pa
from core_rs import Operator, evaluate_rule

table = pa.table({
    "LOCAL_OUTCOME": pa.array([0, 1, None], type=pa.int64()),
})

# Direct per-row verdicts
check = Operator.from_outcome("LOCAL_OUTCOME")
print("direct check:", check.collect(table).to_pylist())

# The same column used in custom YAML
custom_yaml = """\
Check:
  all:
    - {name: LOCAL_OUTCOME, operator: from_outcome}
Outcome:
  Message: external verdict failed
  Output Variables: [LOCAL_OUTCOME]
"""
result = evaluate_rule(custom_yaml, [table], format="custom")
report = result.reports[0]
print("rule outcome:", report.outcome)
print("failing rows:", [finding.row_number for finding in report.findings])
print("output values:", report.findings[0].values)
```

Output:

```text
direct check: ['pass', 'fail', 'skip']
rule outcome: fail
failing rows: [2]
output values: {'LOCAL_OUTCOME': 1}
```

For usage constraints and error behavior (required input columns, supported rule shapes, and so on), see the [Python API Reference](api/checks.md) and [Detailed input and evaluation semantics](developers.md#detailed-input-and-evaluation-semantics).

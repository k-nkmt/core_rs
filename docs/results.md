# Results and Diagnostics

English | [日本語](ja/results.md)

`evaluate_rule` / `Rule.evaluate` return a read-only `RuleEvaluationResult`.

## Top-level execution status

Independent of any rule outcome, `result.status` tells you whether the engine was able to run the evaluation:

| `result.status` | Meaning |
| --- | --- |
| `accepted` | The rule was accepted for evaluation; check the individual reports for their evaluation statuses |
| `error` | A problem — such as malformed YAML — occurred before data was even read |
| `unsupported` | Something not supported by this implementation — such as an unsupported YAML feature — was found before data was read |

### Per-rule results

Each rule execution carries a `status` and an `outcome` separately.
Data violations (`fail`) are clearly distinguished from rows skipped because they are out of scope or missing columns (`skip`), and from missing reference data or other inputs (`incomplete`).

| `status` | Meaning |
| --- | --- |
| `succeeded` | Evaluation executed |
| `incomplete` | Required reference data or inputs were missing, so evaluation could not complete |
| `unsupported` | The rule syntax is valid, but it uses features this implementation does not yet support |
| `error` | Evaluation could not run because of a rule definition error or an unexpected failure |

When evaluation executes, `outcome` holds one of the following values. When evaluation cannot execute, `outcome` is `None`:

| `outcome` | Meaning |
| --- | --- |
| `pass` | No violations found |
| `fail` | Violations found |
| `skip` | Rows could not be evaluated — out of scope, missing columns, or similar |

## Behavior when columns or data are missing

- If a column needed by a check does not exist, processing does not stop: the affected rows or dataset become `skip` (typically `row_skipped`).
- Aggregations over a missing column are likewise `skip`; but when the column exists and matches zero rows, the aggregation is evaluated as a legitimate empty result (`0`, an empty list, `None`, etc.).
- When required inputs are missing — reference data, join targets, required metadata — the result is `incomplete`.

For details on exceptions and edge cases around `exists`, `from_outcome`, standalone `Operations.*`, unset scopes, and more, see [Detailed input and evaluation semantics](developers.md#detailed-input-and-evaluation-semantics).

## Extracting results

Results are stored in different attributes depending on their kind:

- `result.reports`: ordinary per-dataset reports
- `result.define_presence`: reports for domain-presence rules over Define-XML
- `result.study` / `result.study_finding`: reports for study-level rules

These helpers are convenient for extraction:

- `result.iter_findings()`: iterate across all findings
- `result.to_dict()`: extract everything as an independent copy of plain `dict` / `list` values

Finding types are `RecordFinding`, `DatasetFinding`, `GroupFinding`, `VariableFinding`, `DefineDatasetFinding`, and `StudyFinding`; field details are collected in the [Python API Reference](api/results.md).

## Reading diagnostics

Diagnostics contain a `code` and a descriptive `message`, with `path` / `line` / `column` when applicable:

| `code` | Meaning and what to do |
| --- | --- |
| `out_of_scope` | `skip` because the scope conditions did not match. Not a violation |
| `row_skipped` | `skip` because rows could not be judged — missing columns, etc. Not a violation; check the data or column names if needed |
| `empty_input` | `skip` because the input was empty. Not a violation |
| `missing_reference` / `missing_define` / `missing_attribute` / `unresolved_reference` | `incomplete` because reference data or metadata was missing. Supply the missing inputs or metadata |
| `invalid_definition` / `unsupported_definition` | A problem with the rule YAML or definition, surfaced before data is read. Check the YAML syntax and the features used |
| `metadata_mismatch` / `evaluation_error` | `error`. Input metadata mismatch or an unexpected failure |

## Runnable example

Apply a rule scoped to `LB` alone against two tables — `LB` and `DM` — and observe the difference between extracting violations and skip reasons:

```python
import pyarrow as pa
from core_rs import BooleanLogic, Operator, Rule, Scope, domain_table

lb_raw = pa.table({
    "USUBJID": ["01", "02"],
    "LBTEST": ["ALB", "ALB"],
    "LBORRES": [4.0, None],
})
dm_raw = pa.table({"USUBJID": ["01", "02"], "AGE": [30, 40]})

lb = domain_table(lb_raw, domain="LB")
dm = domain_table(dm_raw, domain="DM")

check = BooleanLogic.all([
    Operator.equal_to("LBTEST", value=pa.scalar("ALB")),
    Operator.empty("LBORRES"),
])

rule = Rule.record_data(
    check=check,
    scope=Scope(domains_include=["LB"]),
    message="ALB result is missing",
    sensitivity="record",
    output_variables=["USUBJID"],
)

result = rule.evaluate([lb, dm])

d = result.to_dict()
print("evaluated datasets (to_dict):", len(d["reports"]))

for report in result.reports:
    print(report.domain, ":", report.status, "/", report.outcome,
          "/ reason:", report.diagnostic.code if report.diagnostic else "-")

print("findings:")
for source, finding in result.iter_findings():
    print("  row:", finding.row_number, dict(finding.values))
```

Output:

```text
evaluated datasets (to_dict): 2
LB : succeeded / fail / reason: -
DM : succeeded / skip / reason: out_of_scope
findings:
  row: 2 {'USUBJID': '02'}
```

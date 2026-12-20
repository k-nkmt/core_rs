# Getting Started

English | [日本語](ja/getting-started.md)

CORE Open Rust Engine (core_rs) is available in two forms: as a CLI application and as an engine (Python library).

## Reference files

Some checks need reference files during validation.

Rules and other reference inputs can be fetched from the CDISC Library either with the Python `cdisc-library-client` library or using the CLI.

Besides fetching with a CDISC API key, running the `tools/prepare_published_fixtures.py` script downloads rules, controlled terminology, and more from `cdisc-org/core-contributor` and `cdisc-org/cdisc-rules-engine`. (When fetching and using these, please follow the licenses of those repositories.)

## Using the standalone CLI

Download the executable for your OS from the GitHub Releases page and prepare a catalog using `update-cache`, as described in the [CLI Guide](cli.md).
Flags and parameters largely follow the CDISC [reference implementation](https://github.com/cdisc-org/cdisc-rules-engine).

```sh
core-rs validate -ca ./catalog -s sdtmig -v 3.4 -d ./submission -o ./report
```

No Python environment is required to run it.
See the [CLI Guide](cli.md) for the full option reference.

## Using the Python library

### Installation

```sh
pip install core_rs
```

### Running a CDISC rule from YAML

```python
from pathlib import Path
from core_rs import evaluate_rule, read_dataset

rule_yaml = Path("rules/CORE-000504.yaml").read_text(encoding="utf-8")
ae = read_dataset("submission/ae.xpt")

# Pass tables as a list, even a single one
report = evaluate_rule(rule_yaml, [ae]).reports[0]
print(report.status, report.outcome, len(report.findings))
```

`read_dataset` loads XPT or Dataset-JSON files and also attaches dataset information such as the domain. Always pass tables to `evaluate_rule` as a list — `[ae]` even for a single table.

### Combining checks

You can combine check conditions, messages, and output variables, and use them both for direct single-table checks and for full rule evaluation:

```python
import pyarrow as pa
from core_rs import BooleanLogic, Operator, Rule

# Data to validate (an Apache Arrow table)
ae = pa.table({
    "USUBJID": ["01", "02"],
    "AESER": ["Y", "Y"],
    "AEOUT": ["RECOVERED", None],
})

# Compose the logic
check = BooleanLogic.all([
    Operator.equal_to("AESER", value=pa.scalar("Y")),
    Operator.empty("AEOUT"),
])

# 1) Direct check on one table
print("direct check:", check.collect(ae).to_pylist())

# 2) Evaluate as a rule with a message and output variables
rule = Rule.record_data(
    check=check,
    message="Serious AE is missing outcome (AEOUT)",
    sensitivity="record",
    output_variables=["USUBJID", "AESER", "AEOUT"],
)
report = rule.evaluate([ae]).reports[0]
print("status / outcome:", report.status, report.outcome)
print("failing row:", report.findings[0].row_number)
print("output values:", report.findings[0].values)
```

Output:

```text
direct check: ['pass', 'fail']
status / outcome: succeeded fail
failing row: 2
output values: {'USUBJID': '02', 'AESER': 'Y', 'AEOUT': None}
```

For narrowing rule targets by domain or class, and for attaching dataset information to in-memory tables, see [Inputs and Reference Data](inputs.md).

## Next steps

- For execution statuses (`status`), rule verdicts (`outcome`), findings, and how to read diagnostics for skips or missing inputs, see [Results and Diagnostics](results.md).
- For passing data and reference data, see [Inputs and Reference Data](inputs.md).
- For building with engine parts and custom extensions from Python, see [Using as a Python Engine](engine-usage.md).
- For supported rule forms and verified runnable examples, see the [Specification Reference](spec/index.md).
- For API details, see the [Python API Reference](api/index.md).
- To reproduce validation locally, see [Reproducing the test suite](developers.md#reproducing-the-test-suite).

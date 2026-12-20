# Design of CORE Open Rust Engine (core_rs)

English | [日本語](ja/design.md)

## Technology choices

**Implemented in Rust**: efficient processing makes it well suited to large datasets and large rule sets. It can also be distributed as a standalone executable without requiring users to manage a Python environment or its dependencies.

**Built on Apache Arrow**: Arrow is a columnar data format used across pandas, Polars, DuckDB, R, and many other languages and analytical tools. It enables data to be shared across tools and languages while retaining column types. Dataset-JSON types and metadata can be represented in Arrow.

## Modular architecture

Beyond validating an entire submission in one CLI run, you can compose only the pieces you need — a single rule, a single table, or individual check conditions — or merge verdicts computed by your own analysis code into the same result format. That makes the engine easy to embed in data-building pipelines and tests.

The Rust core owns rule interpretation, evaluation, and diagnostics; file loading and language-specific interfaces sit outside it as thin layers.

Because Arrow is the common input contract, the architecture makes it straightforward to add bindings for other languages — R among them — or to integrate with existing systems, alongside the standalone CLI and Python bindings already provided.

## Transparency and trust

The source code is public and will never be made private.
That is why the project name includes `Open`.

You can inspect the source code to verify how the engine processes data.

Individual processing components are designed to run on their own. The [Specification Reference](spec/index.md) documents the upstream specification, illustrated by verified examples and their results where available.

Behavior can also be reproduced through the tests described in [Reproducing the test suite](developers.md#reproducing-the-test-suite).

## Differences from the reference implementation

Because the technology differs substantially from that of the CDISC [reference implementation](https://github.com/cdisc-org/cdisc-rules-engine), the engine was designed and implemented from scratch using the CDISC Open Rules specification and its [test data](https://github.com/cdisc-org/core-contributor).

Minor behavioral differences from the reference implementation may therefore exist.
The following differences are known.

- The `POOLDEF` domain is treated as `POOLDEF` rather than as `PO`, as specified in CORE-000235 (v1).
- If a YAML mapping contains duplicate keys, the rule is not evaluated. The CLI issues a warning, and the API reports a definition error (`invalid_definition`).

## Current status and roadmap

All 621 SDTM rules supported by reference implementation v1.0 are implemented and tested.
Some operations not yet used by those rules are still unimplemented, and I plan to expand coverage in future updates.
After USDM and JSONata support, R bindings and more are under consideration.
I also plan to prioritize support for and verification against PMDA rules.

# CORE Open Rust Engine (core_rs) Documentation

English | [日本語](ja/index.md)

## User Guides

- [Getting Started](getting-started.md) — installation and your first validation
- [Design](design.md) — technology and architecture
- [Inputs and Reference Data](inputs.md) — loading files, Arrow tables, and reference data
- [Results and Diagnostics](results.md) — `status` / `outcome`, behavior with missing inputs, diagnostic codes
- [Using the Engine from Python](engine-usage.md) — combining validation components, custom YAML, external verdicts
- [Using the CLI application](cli.md) — standalone CLI commands, options, and local catalog operation

## Reference

- [Specification Reference](spec/index.md) — correspondence with the official CDISC specification (upstream) and verified runnable examples
- [Python API Reference](api/index.md) — detailed specification of functions, classes, and result fields

## For Developers

- [Developer Guide](developers.md) — reproducing the test suite, supported scope and limits, detailed input/evaluation semantics, and Rust documentation

## License

This project is licensed under the GNU Affero General Public License v3.0 or later — see `LICENSE` at the repository root. CDISC-derived documentation and bundled data in this repository (such as `docs/spec/` and the reference tables) are MIT-licensed. Their attribution and the Rust dependency license texts are collected in `THIRD_PARTY_NOTICES.yml` at the repository root.

```{toctree}
:hidden:
:caption: User Guides

getting-started
design
inputs
results
engine-usage
cli
```

```{toctree}
:hidden:
:caption: Reference

spec/index
api/index
```

```{toctree}
:hidden:
:caption: For Developers

developers
```


# Repository Guidelines

## Core Principles

- Keep the engine focused on validation. Rust owns rule interpretation, evaluation, and diagnostics. Python bindings, when present, are thin adapters.
- Use Arrow as the input contract. Keep evaluation components usable with only the inputs they need. Callers provide data and reference inputs explicitly.
- Support Arrow columns representing all Dataset-JSON data types (including native date, time, datetime, decimal, and boolean types needed for standards such as ADaM), rather than assuming string/numeric XPT-only columns.
- Use `uv` for Python dependency management and commands when Python is involved.
- Treat upstream rule and fixture originals (`upstream/`) as read-only. Do not edit inputs or expected results to match the implementation.
- Keep execution status separate from Check outcome; never coerce unsupported forms or missing inputs into pass.
- Keep public specifications in `docs/` (reserving `docs/spec/` exclusively for upstream specification comparison) rather than duplicating specification prose in production code comments.
- Keep Rust unit tests in external test files (e.g., `*_tests.rs`) rather than inline `#[cfg(test)]` modules inside production source files.
- This project is licensed under AGPL-3.0-or-later (`LICENSE`); preserve MIT attribution for CDISC-derived documentation and bundled reference data in `THIRD_PARTY_NOTICES.yml`.

## Repository Layout

| Path | Role |
| --- | --- |
| `src/` | Rust validation core (`core_rs`): `core/` (inventory, scope, types), `check/` (leaf operators and three-valued Boolean engine), `operations/` (aggregations and reference queries), `matching/` (dataset joins, SUPP/RELREC), `reference/` (Define-XML, Library, CT, STF, external dictionaries), `rule/` (YAML decoder, typed IR, validator, evaluators, reports), `digest.rs` (SHA-256). |
| `crates/core_rs_io/` | Dataset file readers (XPT v5, Dataset-JSON `.json`/`.ndjson`/`.dsjc`) producing Arrow tables with file SHA-256 metadata. Shared by CLI and Python. |
| `crates/core_rs_cli/` | Standalone `core-rs` CLI binary (`validate`, `update-cache`, `self-update`), catalog management, and deterministic 6-section JSON / 6-sheet XLSX report writers. |
| `python/` | PyO3 (`abi3-py310`) native adapter (`binding.rs`) and thin Python package (`python/core_rs/`). Built via `maturin`. |
| `tests/` | Rust integration tests grouped by domain (`checks`, `operations`, `matching`, `record_rules`, `metadata_rules`, `references`, `submission_rules`, `contracts`) and Python tests + spec cases (`tests/python/`). |
| `docs/` | Public Sphinx/MyST documentation (`docs/ja/` for Japanese guides). Specification pages under `docs/spec/` are generated from `docs/_source/spec/` and `tests/python/cases/`. |
| `tools/` | Maintenance scripts: spec-doc renderer (`render_spec_docs.py`) and published-rule regression helpers (`prepare_published_fixtures.py`, `check_published_fixtures.py`). |
| `.github/workflows/` | Release automation for CLI binaries (GitHub Releases + `SHA256SUMS`) and Python wheels/sdist (PyPI Trusted Publishing). |
| `upstream/` | Ignored local read-only checkout of upstream CDISC rules, schemas, and fixtures used only for optional regression checks. Never required for normal builds or tests. |

## Build and Verification

Rust toolchain is pinned in `rust-toolchain.toml` (`1.100.0`). Always build and test with `--locked` unless intentionally updating dependencies.

```sh
# Rust formatting and full workspace tests (core + io + cli + python binding)
cargo fmt --all -- --check
PYO3_PYTHON=$(pwd)/.venv/bin/python cargo test --workspace --locked

# Standalone CLI release binary (output: target/release/core-rs)
cargo build -p core_rs_cli --bin core-rs --release --locked

# Python environment, abi3-py310 native build, and Python test suite
uv sync --locked --no-install-project
uv run --no-sync maturin develop --locked
PYTHONPATH=tests/python uv run --no-sync python -m unittest discover -s tests/python

# Verify generated specification docs are up to date (omit --check to regenerate)
uv run --no-sync python tools/render_spec_docs.py --check

# HTML documentation (run `maturin develop` first so autodoc can import `core_rs`)
uv run --no-sync sphinx-build -W --keep-going -b html docs docs/_build/html
uv run --no-sync sphinx-build -W --keep-going -b html -c docs -D language=ja docs/ja docs/_build/html/ja

# Rust API docs
cargo doc --locked --no-deps
```

## Notes for Changes

- Changes to `src/`, `crates/core_rs_io/`, or `python/binding.rs` require rerunning `uv run --no-sync maturin develop --locked` before Python tests pick them up.
- Never edit generated files under `docs/spec/` directly; edit `docs/_source/spec/` or `tests/python/cases/` and regenerate with `tools/render_spec_docs.py`.
- Keep `core-rs validate` strictly offline; network access belongs only to `update-cache` and explicit `self-update`.

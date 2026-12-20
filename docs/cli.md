# Using the CLI application

English | [日本語](ja/cli.md)

CORE Open Rust Engine (core_rs) is distributed as a standalone CLI application named `core-rs`. Its subcommands and options follow those of the [CDISC reference implementation (`cdisc-rules-engine`)](https://github.com/cdisc-org/cdisc-rules-engine). It runs without a Python runtime and shares its file reading and validation functionality with the `core_rs` Python package.

## Installation and updates

Download the archive for your platform from GitHub Releases (`x86_64-pc-windows-msvc`, `aarch64-apple-darwin`, or `x86_64-unknown-linux-gnu`).

```sh
core-rs --version            # print the installed CLI version
core-rs self-update --check  # check whether a newer release is available
core-rs self-update          # prompt on stderr, then replace the binary
```

## CLI parsing differences vs. the Python (`click`) reference CLI

Argument parsing uses Rust's `clap` and differs from Python's `click` in the following respects:

| Area | `core-rs` (`clap`) behavior | Notes / examples |
| --- | --- | --- |
| Multi-character short aliases (`-ca`, `-dp`, `-dxp`, `-ss`, `-ft`, `-er`, `-lr`, `-ct`, `-of`) | Expanded to their long option only when passed as a separate space-delimited token | Use `-ca ./catalog`; `-ca=./catalog` is rejected (use `--cache=./catalog` with `=`) |
| Multi-value options (`-r`, `-er`, `-dp`, `-ft`, `-lr`, `-ct`, `--extra-table`, `--additional-ig`, `--reference-table`) | **One value per flag occurrence** | Repeat the flag (`-r CORE-000001 -r CORE-000007`); space-separated lists after one flag (`-r A B`) are rejected |
| Multiple `-of` / `--output-format` values | Accepts comma-separated, repeated, or space-separated values | `-of JSON,XLSX` or `-of JSON -of XLSX` (ASCII case-insensitive) |
| `--empty-to-null` | Takes an explicit boolean argument | Pass `--empty-to-null false` or `--empty-to-null=false` (default `true`) |
| `-v` / `--version` scope | Meaning depends on subcommand | Root `-V` / `--version` prints CLI version; `validate` & `update-cache` `-v` / `--version` sets the CDISC standard version (`3.4` or `3-4`); `self-update --version` sets the target CLI release (`0.2.0` / `v0.2.0`) |
| `-c` short flag | Available on `update-cache` only | On `validate`, use `-ca`, `--cache`, or `--cache-path` |
| Catalog (`-ca`) & external dictionaries | Uses original YAML + CDISC Library JSON + `index.json` (no `.pkl` caches); external dictionaries are independent paths | Populate catalogs with `core-rs update-cache` |

## `validate` — Offline validation

`validate` never accesses the network. It reads local datasets (`.xpt`, Dataset-JSON `.json` / `.ndjson` / `.dsjc`) and local reference assets.

```sh
core-rs validate \
  -ca ./catalog -s sdtmig -v 3.4 \
  -d ./submission -dxp ./submission/define.xml \
  -ct sdtmct-2025-03-28 \
  -of JSON,XLSX -o ./result/report
```

### Options

| Option | Short / alias | Description |
| --- | --- | --- |
| `--cache <DIR>` | `-ca`, `--cache-path` | Local catalog directory (original rule YAML, IG/Model JSON, CT, `index.json`) |
| `--standard <NAME>` | `-s` | Target CDISC standard (e.g., `sdtmig`) |
| `--version <VER>` | `-v` | Standard version (`3.4` and `3-4` are both accepted) |
| `--substandard <NAME>` | `-ss` | Substandard (for TIG) |
| `--data <DIR>` | `-d` | Submission directory scanned recursively for supported dataset files |
| `--dataset-path <PATH>` | `-dp` (repeatable) | Explicit dataset file path(s) in submission order |
| `--filetype <EXT>` | `-ft` (repeatable) | Filter `--data` discovery by extension (e.g., `-ft xpt`) |
| `--define-xml-path <PATH>` | `-dxp` | Path to Define-XML |
| `--stf-path <PATH>` | — | Path to Study Tagging File (STF) |
| `--extra-table <NAME=PATH>` | (repeatable) | Additional named Arrow reference table |
| `--rules <ID>` | `-r`, `--rule` (repeatable) | Run only the specified rule ID(s) |
| `--exclude-rules <ID>` | `-er`, `--exclude-rule` (repeatable) | Exclude the specified rule ID(s) |
| `--local-rules <PATH>` | `-lr` (repeatable) | Local rule YAML file or directory |
| `--rule-format <FMT>` | — | `cdisc` (default) or `custom` (lightweight custom YAML) |
| `--controlled-terminology-package <PKG>` | `-ct` (repeatable) | CT package(s) to load (also reads `CT` env var) |
| `--whodrug` / `--meddra` / `--medrt` / `--unii` / `--snomed <DIR>` | — | External dictionary directory (independent of `--cache`) |
| `--loinc <DIR>` / `--loinc-version <VER>` | — | LOINC directory and explicit version |
| `--output <PATH>` | `-o` | Output report path (extension added or shared stem resolved for multi-format) |
| `--output-format <FMT>` | `-of` | `JSON` (default), `XLSX`, or `JSON,XLSX` (`XLSX` requires `-o`) |
| `--empty-to-null <BOOL>` | — | Convert Dataset-JSON empty strings to null (default `true`; does not affect XPT) |
| `--skip-invalid-datasets` | — | Exclude unreadable dataset files and continue (default aborts with all per-file errors) |

### Catalog and reference input notes

- `--cache` uses `<DIR>/index.json` when present; without an index it falls back to auto-discovering the standard subdirectories (`library/*.json`, `ct/*.json`, `rules/**/*.yml`), so a plain directory of CDISC Library exports works as a catalog. A directory with none of those is an error.
- If a rule YAML file is malformed (YAML syntax errors or duplicate keys) or lacks `Core.Id`, the file is excluded. A `rule/invalid_rule_yaml` or `rule/missing_rule_id` warning is recorded in `Conformance_Details` and in the stdout `warnings`, and validation continues with the remaining valid rules. This applies to both catalog `rules/` auto-discovery and `-lr` files. Validation aborts with an error if no valid rules remain.
- Define-XML 1.0 (ODM 1.2) is not supported: the file is excluded non-fatally, recorded as a warning in `Conformance_Details`, and validation proceeds without Define-XML.
- Dataset files are validated once at the start. By default, validation aborts with a single error listing every unreadable file. With `--skip-invalid-datasets`, unreadable files and the remaining members of any incomplete split domain are excluded and recorded as warnings in `Conformance_Details` and the stdout `warnings`.

### Reports, overwrite safety, and exit codes

- **Standard output**: On success, the CLI prints one JSON object with `report_paths`, `summary`, and `warnings`. It includes the full report in `payload` only when `-o` is omitted. Errors go to stderr.
- **Six-section JSON / six-sheet XLSX**: Each JSON section maps one-to-one to an XLSX worksheet:
  1. `Conformance_Details` / `Conformance Details` (includes `engine_version` / `CORE Open Rust Engine Version`, plus one row per supplied external dictionary)
  2. `Dataset_Details` / `Dataset Details` (includes per-file raw `sha256`)
  3. `Issue_Summary` / `Issue Summary` (exactly one clean `{dataset, core_id, message, issues}` record per dataset/rule pair, including unified split-domain files)
  4. `Issue_Details` / `Issue Details` (structured in JSON with `executability`, `USUBJID`, `SEQ`, and study/define-presence findings; flattened human-readable columns in XLSX)
  5. `Rules_Report` / `Rules Report` (clean entries with `version` from `Core.Version` plus `cdisc_rule_id` / `fda_rule_id` filtered to the active standard/version)
  6. `Artifact_Hashes` / `Artifact Hashes` (deterministic audit table of all datasets, loaded references, and evaluated rules; rule rows include both raw YAML `source_sha256` and execution-only `definition_sha256` over the 8 execution root keys)
- **Deterministic output**: Execution timestamps, elapsed runtimes, and file modification times are intentionally omitted so identical inputs produce byte-for-byte identical JSON and XLSX reports; SHA-256 digests provide provenance instead.
- **Overwrite protection**: Existing `.json` / `.xlsx` files are overwritten only when confirmed to be prior `core-rs` validation reports; all resolved targets are checked before writing any file.
- **Exit codes**: `0` when validation completes and writes reports (whether or not findings exist); nonzero on configuration, input, setup, or overwrite-protection failures.

## `update-cache` — Downloading and updating a local catalog

Downloads CDISC Library assets and original rule YAML into a reusable offline catalog.

```sh
core-rs update-cache \
  -c ./catalog -s sdtmig -v 3.4 \
  --additional-ig sdtmig-md:1.0 \
  -ct sdtmct-2025-03-28
```

| Option | Short / alias | Description |
| --- | --- | --- |
| `--cache-path <DIR>` | `-c`, `--cache`, `-ca` | Target catalog directory (required) |
| `--apikey <KEY>` | — | CDISC Library API key (`CDISC_LIBRARY_API_KEY` env var recommended; never written to cache or output) |
| `--standard <NAME>` / `--version <VER>` | `-s` / `-v` | Target standard and version |
| `--substandard <NAME>` | `-ss` | Substandard (for TIG) |
| `--additional-ig <STD:VER>` | (repeatable) | Additional IG (for Define-XML 2.1 multi-IG submissions) |
| `--controlled-terminology-package <PKG>` | `-ct` (repeatable) | CT package(s) to download |
| `--no-ct-catalog` | — | Skip fetching the CT package catalog |
| `--rules-url <URL>` / `--rules-dir <DIR>` | — | Source for original rule YAML |
| `--reference-table <NAME=PATH_OR_URL>` | (repeatable) | Register a reference table |
| `--api-base-url <URL>` | — | API base URL (default `https://library.cdisc.org/api`) |

Assets are validated and written to content-hashed paths before `index.json` is updated as a single operation, so a failed update leaves the previous catalog intact. Malformed rule YAML files (syntax errors or duplicate keys) or files lacking `Core.Id` are skipped and recorded in the summary's `warnings` array, while valid rules continue to be cataloged. Rules that only fail engine-level definition validation (for example, those using an unsupported operator) are still cataloged and recorded in `warnings`. Malformed IG, Model, or CT JSON causes the entire update to fail.

## `self-update` — Updating the CLI binary

Replaces the running `core-rs` executable from GitHub Releases. Network access occurs only when invoked explicitly, and every download must pass both **GitHub's per-asset release digest** and **`SHA256SUMS`** verification before replacement.

```sh
core-rs self-update --check
core-rs self-update --yes
core-rs self-update --version 0.2.0
```

| Option | Short / env var | Description |
| --- | --- | --- |
| `--check` | — | Check for updates and print JSON summary without replacing the binary |
| `--version <VER>` | — | Check or install a specific release (`0.2.0` or `v0.2.0`; supports downgrades) |
| `--yes` | `-y` | Replace without interactive confirmation |
| `--repo <OWNER/REPO>` | `CORE_RS_UPDATE_REPO` | Release repository (default `k-nkmt/core_rs`) |
| `--token <TOKEN>` | `GITHUB_TOKEN` | Optional GitHub token (redacted from errors and help output) |

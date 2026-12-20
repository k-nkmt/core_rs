# FDA helper reference tables for the published SDTM tests

These JSON files are snapshots of the FDA helper reference tables bundled
with the MIT-licensed CDISC CORE rules engine.
The local filename stem is the table name used by the published rule.

| Reference | Upstream file | Published rule |
| --- | --- | --- |
| `cg_taugs` | `resources/helper_data/taugs.json` | CORE-002050 |
| `fda_submission_standards` | `resources/helper_data/fda-submission-standards.json` | CORE-002057 |

The regression runner loads the local files as Arrow reference tables.
They are fixed test inputs. Use a separately selected reference version
for other evaluations.

## License

The helper tables are part of the CDISC CORE rules engine, distributed
under the MIT license (`Copyright (c) 2022 cdisc`) — full license text in
`THIRD_PARTY_NOTICES.yml` at the repository root.

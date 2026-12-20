# Dictionaries for the fixed published SDTM tests

These small fixtures reproduce lookup behavior for 24 MedDRA cases and seven
WHODrug cases using values from the pinned SDTM test workbooks. The files use
the layouts read by the engine and artificial version tokens. Use the licensed
MedDRA 29.0 and WHODrug GLOBAL C3 20220301 distributions for release verification.

| File | Workbook source under `upstream/sdtm_rules/` |
| --- | --- |
| `meddra/llt.asc` | `CORE-002008/positive/01`, LLT code and term columns in `ae.xpt` and `mh.xpt` |
| `meddra/pt.asc` | `CORE-002015/positive/01`, `AEPTCD` and `AEDECOD` |
| `meddra/hlt.asc` | `CORE-002013/positive/01`, `AEHLTCD` and `AEHLT` |
| `meddra/hlgt.asc` | `CORE-002014/positive/01`, `AEHLGTCD` and `AEHLGT` |
| `meddra/soc.asc` | `CORE-002047/positive/01`, `AEBDSYCD` and `AEBODSYS`. The code-only rows come from `CORE-002074`: `10005329` in positive worksheet row 5 and `10042613` in the unflagged negative worksheet row 7. |
| `whodrug/ATC.csv` | `CORE-002052/positive/01`, `CMCLASCD` and `CMCLAS` from the row with both values. |
| `whodrug/MP.csv`, `whodrug/ThG.csv` | `CORE-002103/positive/01`, distinct nonempty `CMDECOD` values. The product IDs and the `Z99ZZ` link in `ATC.csv` are synthetic. The link provides the join needed by the C3 reader and makes no claim about drug classification. |

From the repository root, pass the dictionary directories directly and use a
fresh output directory for each run.

```sh
uv run --no-sync python tools/check_published_fixtures.py \
  --library-dir upstream/reference-data-verified/library \
  --ct-dir upstream/reference-data-verified/ct \
  --meddra-dir tests/fixtures/published_dictionaries/meddra \
  --whodrug-dir tests/fixtures/published_dictionaries/whodrug \
  --output-dir /tmp/core-rs-published-dictionaries \
  --case CORE-002008 --case CORE-002009 --case CORE-002010 --case CORE-002011 \
  --case CORE-002012 --case CORE-002013 --case CORE-002014 --case CORE-002015 \
  --case CORE-002031 --case CORE-002047 --case CORE-002073 --case CORE-002074 \
  --case CORE-002052 --case CORE-002092 --case CORE-002103
```

The runner records the explicit file paths and the versions read from the
fixture files as ordinary reference provenance; the artificial version tokens
do not make the references `synthetic`. When no WHODrug directory is supplied,
the separately pinned public-ATC fallback may still be used for its approved
workbook digests and is marked synthetic. An explicit directory takes
precedence for its dictionary family.

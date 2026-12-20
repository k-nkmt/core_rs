# CT fixtures for the fixed published SDTM tests

`sdtmct-2025-09-26.json` is a minimal CT package in the same JSON shape as the
verified CT snapshots. It covers the CDISC term codes used by the pinned
`CORE-001080/positive/02` TS workbook: `C49487`, `C49488`, and `C49563`.

Pass it before the verified CT directory; package lookup uses the first
directory containing the requested package, and the verified export now
contains its own `sdtmct-2025-09-26.json` (whose retired `C49563` term cannot
validate the pinned positive workbook row that the upstream engine recorded
as clean):

```sh
--ct-dir tests/fixtures/published_ct --ct-dir upstream/reference-data-verified/ct
```

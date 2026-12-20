"""Rule text and dataset metadata shared by cases and tests."""

from pathlib import Path

import pyarrow as pa

COMPARISON_RULE = """\
Authorities:
  - Organization: Example
    Category: {}
    Standards:
      - Name: Example
        Version: "1"
        References:
          - {Origin: Example, Rule Identifier: {Id: FIRST-RUN}, Version: "1"}
Core: {Id: FIRST-RUN, Status: Draft, Version: "1"}
Description: Flag records where IDVAR is the literal VISIT.
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [DS]}
Outcome:
  Message: matched
  Output Variables: [IDVAR]
Check:
  all:
    - {name: IDVAR, operator: equal_to, value: VISIT, value_is_literal: true}
""".rstrip("\n")
COMPARISON_DATASET = {"dataset_id": "DS", "domain": "DS"}
DS_BATCHES = [
    {"IDVAR": ["VISIT"], "VISIT": ["SCREENING"]},
    {"IDVAR": pa.array([], type=pa.string()), "VISIT": pa.array([], type=pa.string())},
    {"IDVAR": ["VISITNUM", None], "VISIT": ["VISITNUM", None]},
]

MS_MB_PRESENCE_RULE = """\
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: MS
      operator: exists
    - name: MB
      operator: not_exists
Core:
  Id: SYNTH-SPEC-001
  Status: Draft
  Version: '1'
Description: "Synthetic fixture: flag a submission where the MS dataset is present but the MB dataset is missing."
Executability: Fully Executable
Outcome:
  Message: "MB dataset is missing although the MS dataset is present."
  Output Variables:
    - MS
    - MB
Rule Type: Domain Presence Check
Scope:
  Classes:
    Include:
      - FINDINGS
  Domains:
    Include:
      - MS
Sensitivity: Dataset
"""

MS_TARGET = {
    "dataset_id": "ms.xpt",
    "domain": "MS",
    "dataset_class": "FINDINGS",
    "file_name": "ms.xpt",
}

SSSTRESC_DTHFL_RULE = """\
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: SSSTRESC
      operator: equal_to
      value: DEAD
      value_is_literal: true
    - name: DTHFL
      operator: not_equal_to
      value: Y
      value_is_literal: true
Core:
  Id: SYNTH-SPEC-002
  Status: Draft
  Version: '1'
Description: "Synthetic fixture: flag subjects whose survival status is dead without a death flag in DM."
Executability: Fully Executable
Match Datasets:
  - Keys:
      - USUBJID
    Name: SS
Outcome:
  Message: "DTHFL in the DM dataset is not 'Y' although SSSTRESC in the SS dataset is 'DEAD'."
  Output Variables:
    - DTHFL
    - SSTESTCD
    - SSSTRESC
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - SPECIAL PURPOSE
  Domains:
    Include:
      - DM
Sensitivity: Record
"""

SS = {"dataset_id": "ss-id", "name": "SS", "domain": "SS"}

RANDQT_COUNT_RULE = """\
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: $trt_count
      operator: equal_to
      value: 1
    - name: $randqt_count
      operator: less_than
      value: 1
Core:
  Id: SYNTH-SPEC-003
  Status: Draft
  Version: '1'
Description: "Synthetic fixture: flag TS when exactly one treatment is present but the randomization ratio record is missing."
Executability: Fully Executable
Operations:
  - filter:
      TSPARMCD: TRT
    id: $trt_count
    name: TSPARMCD
    operator: record_count
  - filter:
      TSPARMCD: RANDQT
    id: $randqt_count
    name: TSPARMCD
    operator: record_count
Outcome:
  Message: "A RANDQT record is missing although exactly one investigational treatment is present."
  Output Variables:
    - $trt_count
    - $randqt_count
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - TRIAL DESIGN
  Domains:
    Include:
      - TS
Sensitivity: Dataset
"""

ACTARMCD_ARMCD_RULE = """\
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: ACTARMCD
      operator: is_not_contained_by
      value:
        - SCRNFAIL
        - NOTASSGN
        - NOTTRT
        - UNPLAN
      value_is_literal: true
    - name: ACTARMCD
      operator: is_not_contained_by
      value: $armcd_list
Core:
  Id: SYNTH-SPEC-004
  Status: Draft
  Version: '1'
Description: "Synthetic fixture: flag actual arm values outside the trial arm definitions and the permitted unplanned values."
Executability: Fully Executable
Operations:
  - domain: TA
    id: $armcd_list
    name: ARMCD
    operator: distinct
Outcome:
  Message: "ACTARMCD is neither an ARMCD value in the TA dataset nor one of the permitted unplanned values."
  Output Variables:
    - ACTARMCD
    - ACTARM
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - SPECIAL PURPOSE
  Domains:
    Include:
      - DM
Sensitivity: Record
"""

TS = {
    "dataset_id": "ts-id",
    "domain": "TS",
    "dataset_class": "TRIAL DESIGN",
}

DM = {
    "dataset_id": "dm-id",
    "domain": "DM",
    "dataset_class": "SPECIAL PURPOSE",
}

TA = {"dataset_id": "ta-id", "domain": "TA"}

DEATH_RECORD_RULE = (
    (
        Path(__file__).resolve().parents[3]
        / "tests/fixtures/grouped_record_count/death_record_presence.yaml"
    )
    .read_text(encoding="utf-8")
    .rstrip("\n")
)

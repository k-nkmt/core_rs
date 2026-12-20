"""Specification cases."""

from __future__ import annotations

from dataclasses import dataclass, field

from . import fixtures
from .fixtures import ACTARMCD_ARMCD_RULE, DEATH_RECORD_RULE, RANDQT_COUNT_RULE
from .helpers import finding, rule
from .model import Case


@dataclass(frozen=True)
class StandaloneCase:
    """One `Operations` call with its expected value — the standalone
    API's counterpart of a rule's `Operations` item. `table` is
    `None` for operations that read no Arrow input (`minus`)."""

    table: list[dict] | None
    method: str
    kwargs: dict = field(default_factory=dict)
    expected: object = None

DM_OPS_TARGET = fixtures.DM
TA_ENTRY = fixtures.TA
TS_TARGET = fixtures.TS


CASES = {
    "operations.record_count": Case(
        rule=RANDQT_COUNT_RULE,
        target=TS_TARGET,
        tables={"ts-id": [{"TSPARMCD": ["TRT"]}]},
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [],
            "dataset_finding": {
                "dataset_id": "ts-id",
                "message": "A RANDQT record is missing although exactly one investigational treatment is present.",
                "failing_rows": [],
                "values": {
                    "$trt_count": {
                        "value": 1,
                        "contributions": [],
                        "source_dataset_id": "ts-id",
                    },
                    "$randqt_count": {
                        "value": 0,
                        "contributions": [],
                        "source_dataset_id": "ts-id",
                    },
                },
            },
        },
    ),
    "operations.distinct": Case(
        rule=ACTARMCD_ARMCD_RULE,
        target=DM_OPS_TARGET,
        inventory=[DM_OPS_TARGET, TA_ENTRY],
        tables={
            "dm-id": [
                {
                    "ACTARMCD": [
                        "A",
                        "SCRNFAIL",
                        "B",
                        None,
                        "",
                    ],
                    "ACTARM": [
                        "Arm A",
                        "Screen",
                        "Arm B",
                        None,
                        "Empty",
                    ],
                }
            ],
            "ta-id": [{"ARMCD": ["A", "A", None]}],
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                finding(
                    "dm-id",
                    row,
                    values={"ACTARMCD": code, "ACTARM": arm},
                    message="ACTARMCD is neither an ARMCD value in the TA dataset nor one of the permitted unplanned values.",
                )
                for row, code, arm in ((2, "B", "Arm B"), (3, None, None), (4, "", "Empty"))
            ],
        },
    ),
}


GROUPED_SAME_TABLE = rule(
    """  all:
    - name: $dup
      operator: greater_than
      value: 1""",
    domains="{Include: [TS]}",
    outputs="[$dup, TSGRPID]",
    body="""Operations:
  - id: $dup
    operator: record_count
    group: [TSGRPID]
""",
)

GROUPED_CROSS_TABLE = rule(
    """  all:
    - name: $ds_count
      operator: equal_to
      value: 0""",
    domains="{Include: [DM]}",
    outputs="[$ds_count, USUBJID]",
    body="""Operations:
  - id: $ds_count
    operator: record_count
    domain: DS
    group: [USUBJID]
""",
)

DS_ENTRY = {"dataset_id": "ds-id", "domain": "DS", "dataset_class": "EVENTS"}
SS_ENTRY = {"dataset_id": "ss-id", "domain": "SS", "dataset_class": "FINDINGS"}

GROUPED_DISTINCT = rule(
    """  all:
    - name: SSSTRESC
      operator: equal_to
      value: DEAD
      value_is_literal: true
    - name: $ds_dsdecod
      operator: does_not_contain
      value: DEATH
      value_is_literal: true""",
    outputs="[SSSTRESC]",
    body="""Operations:
  - domain: DS
    group: [USUBJID]
    id: $ds_dsdecod
    name: DSDECOD
    operator: distinct
""",
)

CASES.update(
    {
        "operations.grouped_record_count.same_table": Case(
            rule=GROUPED_SAME_TABLE,
            target=TS_TARGET,
            tables={
                "ts-id": [
                    {
                        "TSGRPID": ["A", "A", "B"],
                        "TSPARMCD": ["ADDON", "CURTRT", "ADDON"],
                    }
                ]
            },
            expected={
                "status": "succeeded",
                "outcome": "fail",
                "record_findings": [
                    finding(
                        "ts-id",
                        0,
                        values={"$dup": 2, "TSGRPID": "A"},
                    ),
                    finding(
                        "ts-id",
                        1,
                        values={"$dup": 2, "TSGRPID": "A"},
                    ),
                ],
            },
        ),
        "operations.grouped_record_count.cross_table": Case(
            rule=GROUPED_CROSS_TABLE,
            target=DM_OPS_TARGET,
            inventory=[DS_ENTRY, DM_OPS_TARGET],
            tables={
                "dm-id": [
                    {
                        "USUBJID": ["SUBJ-01", "SUBJ-02"],
                        "ACTARMCD": ["A", "B"],
                    }
                ],
                "ds-id": [
                    {
                        "USUBJID": ["SUBJ-01"],
                        "DSDECOD": ["DOSE REDUCED"],
                    }
                ],
            },
            expected={
                "status": "succeeded",
                "outcome": "fail",
                "record_findings": [
                    finding(
                        "dm-id",
                        1,
                        values={"$ds_count": 0, "USUBJID": "SUBJ-02"},
                    ),
                ],
            },
        ),
        "operations.grouped_distinct.cross_table": Case(
            rule=GROUPED_DISTINCT,
            target=SS_ENTRY,
            inventory=[DS_ENTRY, SS_ENTRY],
            tables={
                "ss-id": [
                    {
                        "USUBJID": ["A", "B", "C"],
                        "SSSTRESC": ["DEAD", "DEAD", "ALIVE"],
                    }
                ],
                "ds-id": [
                    {
                        "USUBJID": ["A", "B", "C"],
                        "DSDECOD": ["DEATH", "NON-DEATH", "OTHER"],
                    }
                ],
            },
            expected={
                "status": "succeeded",
                "outcome": "fail",
                "record_findings": [
                    finding("ss-id", 1, values={"SSSTRESC": "DEAD"}),
                ],
            },
        ),
        "operations.grouped_record_count.published": Case(
            rule=DEATH_RECORD_RULE,
            target=DM_OPS_TARGET,
            inventory=[DS_ENTRY, DM_OPS_TARGET],
            tables={
                "dm-id": [
                    {
                        "USUBJID": ["A", "B"],
                        "DTHFL": ["Y", "Y"],
                    }
                ],
                "ds-id": [
                    {
                        "USUBJID": ["A", "B"],
                        "DSDECOD": ["DEATH", "OTHER"],
                    }
                ],
            },
            expected={
                "status": "succeeded",
                "outcome": "fail",
                "record_findings": [
                    finding(
                        "dm-id",
                        1,
                        values={
                            "USUBJID": "B",
                            "DTHFL": "Y",
                            "$ds_death_count": 0,
                        },
                        message="DTHFL is 'Y' in DM but no DS record with DSDECOD = 'DEATH' exists for the subject.",
                    ),
                ],
            },
        ),
    }
)


MINUS_RECORD = rule(
    """  all:
    - name: TSPARMCD
      operator: equal_to
      value: CTAUG
      value_is_literal: true
    - name: TSVAL
      operator: starts_with
      value: QT Studies
      value_is_literal: true
    - name: TSPARMCD
      operator: not_contains_all
      value: [EGBLIND, EGCTMON]
      value_is_literal: true""",
    classes="[TRIAL DESIGN]",
    domains="{Include: [TS]}",
    outputs="[TSPARMCD, $missing, TSVAL]",
    body="""Operations:
  - id: $distinct
    name: TSPARMCD
    operator: distinct
  - id: $missing
    name: [EGBLIND, EGCTMON]
    operator: minus
    subtract: $distinct
""",
)

MINUS_DATASET = rule(
    """  all:
    - name: TSPARMCD
      operator: not_contains_all
      value: [ADDON, HLTSUBJI]
      value_is_literal: true
    - name: TSVAL
      operator: equal_to
      value: X
      value_is_literal: true""",
    classes="[TRIAL DESIGN]",
    domains="{Include: [TS]}",
    sensitivity="Dataset",
    outputs="[$missing]",
    body="""Operations:
  - id: $distinct
    name: TSPARMCD
    operator: distinct
  - id: $missing
    name: [ADDON, HLTSUBJI]
    operator: minus
    subtract: $distinct
""",
)

# Shortened siblings of the TS `minus` originals: the literal lists
# keep two values instead of the real rules' eight and twenty-seven.
CASES.update(
    {
        "operations.minus_record": Case(
            rule=MINUS_RECORD,
            target=TS_TARGET,
            tables={
                "ts-id": [
                    {"TSPARMCD": ["CTAUG"], "TSVAL": ["QT Studies v1"]},
                    {
                        "TSPARMCD": ["CTAUG", "CTAUG"],
                        "TSVAL": ["other", "QT Studies v2"],
                    },
                ]
            },
            expected={
                "status": "succeeded",
                "outcome": "fail",
                "record_findings": [
                    finding(
                        "ts-id",
                        0,
                        values={
                            "TSPARMCD": "CTAUG",
                            "$missing": ["EGBLIND", "EGCTMON"],
                            "TSVAL": "QT Studies v1",
                        },
                    ),
                    finding(
                        "ts-id",
                        2,
                        batch=1,
                        row=1,
                        values={
                            "TSPARMCD": "CTAUG",
                            "$missing": ["EGBLIND", "EGCTMON"],
                            "TSVAL": "QT Studies v2",
                        },
                    ),
                ],
            },
        ),
        "operations.minus_dataset": Case(
            rule=MINUS_DATASET,
            target=TS_TARGET,
            tables={
                "ts-id": [
                    {"TSPARMCD": ["ADDON", "OTHER"], "TSVAL": ["Y", "Y"]},
                    {"TSPARMCD": ["X2", "X3"], "TSVAL": ["X", "X"]},
                ]
            },
            expected={
                "status": "succeeded",
                "outcome": "fail",
                "record_findings": [],
                "dataset_finding": {
                    "dataset_id": "ts-id",
                    "message": "matched",
                    "failing_rows": [
                        {
                            "batch_ordinal": 1,
                            "row_in_batch": 0,
                            "global_row": 2,
                        },
                        {
                            "batch_ordinal": 1,
                            "row_in_batch": 1,
                            "global_row": 3,
                        },
                    ],
                    "values": {
                        "$missing": {
                            "value": ["HLTSUBJI"],
                            "source_dataset_id": "ts-id",
                        },
                    },
                },
            },
        ),
    }
)


STANDALONE_CASES = {
    "operations.standalone.record_count": StandaloneCase(
        table=[
            {
                "STUDYID": ["CDISC01", "CDISC01", "CDISC02"],
                "FLAGVAR": ["Y", "N", "Y"],
            }
        ],
        method="record_count",
        kwargs={"filter": {"STUDYID": "CDISC01", "FLAGVAR": "Y"}},
        expected=1,
    ),
    "operations.standalone.unfiltered_record_count": StandaloneCase(
        table=[{"USUBJID": ["S1", "S2"]}],
        method="record_count",
        kwargs={},
        expected=2,
    ),
    "parameters.filter": StandaloneCase(
        table=[
            {
                "AESEV": ["SEVERE", "SEVERE", "MILD", None],
                "AEOUT": ["FATAL", "RECOVERED", "FATAL", "FATAL"],
            }
        ],
        method="record_count",
        kwargs={"filter": {"AESEV": "SEVERE", "AEOUT": "FATAL"}},
        expected=1,
    ),
    "operations.standalone.grouped_record_count": StandaloneCase(
        table=[{"USUBJID": ["S1", "S1", "S2"]}],
        method="grouped_record_count",
        kwargs={"group": "USUBJID"},
        expected={"S1": 2, "S2": 1},
    ),
    "operations.standalone.grouped_distinct": StandaloneCase(
        table=[
            {
                "USUBJID": ["A", "A", "A", "B", None],
                "DSDECOD": ["DEATH", "NON-DEATH", "DEATH", "OTHER", "DEATH"],
            }
        ],
        method="grouped_distinct",
        kwargs={"name": "DSDECOD", "group": "USUBJID"},
        expected={"A": ["DEATH", "NON-DEATH"], "B": ["OTHER"]},
    ),
    "operations.standalone.distinct": StandaloneCase(
        table=[
            {
                "DSDECOD": ["DEATH", "DEATH", "WITHDRAWAL", "OTHER", None],
                "CAT": [
                    "CATEGORY 1",
                    "CATEGORY 1",
                    "CATEGORY 1",
                    "CATEGORY 2",
                    "CATEGORY 1",
                ],
                "SCAT": ["SUBCATEGORY A"] * 5,
            }
        ],
        method="distinct",
        kwargs={
            "name": "DSDECOD",
            "filter": {"CAT": "CATEGORY 1", "SCAT": "SUBCATEGORY A"},
        },
        expected=["DEATH", "WITHDRAWAL"],
    ),
    "operations.standalone.grouped_max_date_by": StandaloneCase(
        table=[
            {
                "USUBJID": ["A", "A", "B"],
                "VISITNUM": [1, 2, 1],
                "DSSTDTC": ["2020-01-02T01:30", "2019", "2021-03-01"],
            },
            {
                "USUBJID": ["A"],
                "VISITNUM": [1],
                "DSSTDTC": ["2020-01-05"],
            },
        ],
        method="grouped_max_date_by",
        kwargs={"name": "DSSTDTC", "group": ["USUBJID", "VISITNUM"]},
        expected={("A", 1): "2020-01-05", ("A", 2): "", ("B", 1): "2021-03-01"},
    ),
    "operations.standalone.minus": StandaloneCase(
        table=None,
        method="minus",
        kwargs={
            "name": ["EGBLIND", "EGCTMON", "EGBLIND", "EGRDMETH"],
            "subtract": ["EGCTMON", "EGRDMETH"],
        },
        expected=["EGBLIND"],
    ),
}

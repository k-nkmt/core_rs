"""Specification cases."""

import pyarrow as pa

from . import fixtures
from .fixtures import SSSTRESC_DTHFL_RULE
from .helpers import finding, rule
from .model import Case

DM_TARGET = fixtures.DM
SS_ENTRY = fixtures.SS


CASES = {
    "match.non_pivoted_relationship_unique_check_variable_names": Case(
        rule=SSSTRESC_DTHFL_RULE,
        target=DM_TARGET,
        inventory=[DM_TARGET, SS_ENTRY],
        tables={
            "dm-id": [
                {
                    "USUBJID": ["A", "B", "C", "D"],
                    "DTHFL": [None, "N", "Y", "N"],
                }
            ],
            "ss-id": [
                {
                    "USUBJID": ["A", "B", "C", "D"],
                    "SSTESTCD": ["DEATH", "DEATH", "DEATH", "DEATH"],
                    "SSSTRESC": ["DEAD", "DEAD", "DEAD", "ALIVE"],
                }
            ],
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                finding(
                    "dm-id",
                    0,
                    values={
                        "DTHFL": None,
                        "SSTESTCD": "DEATH",
                        "SSSTRESC": "DEAD",
                    },
                    matched={
                        "dataset_id": "ss-id",
                        "batch_ordinal": 0,
                        "row_in_batch": 0,
                        "global_row": 0,
                    },
                    message="DTHFL in the DM dataset is not 'Y' although SSSTRESC in the SS dataset is 'DEAD'.",
                ),
                finding(
                    "dm-id",
                    1,
                    values={
                        "DTHFL": "N",
                        "SSTESTCD": "DEATH",
                        "SSSTRESC": "DEAD",
                    },
                    matched={
                        "dataset_id": "ss-id",
                        "batch_ordinal": 0,
                        "row_in_batch": 1,
                        "global_row": 1,
                    },
                    message="DTHFL in the DM dataset is not 'Y' although SSSTRESC in the SS dataset is 'DEAD'.",
                ),
            ],
        },
    ),
    "match.non_pivoted_relationship_date_comparison": Case(
        rule=rule(
            "  all:\n"
            "    - {name: MHENDTC, operator: date_greater_than_or_equal_to, value: RFSTDTC}\n",
            body="Match Datasets:\n  - Name: DM\n    Keys: [USUBJID]\n",
            domains="{Include: [MH]}",
            outputs="[MHENDTC, RFSTDTC]",
        ),
        target={"dataset_id": "mh", "domain": "MH", "name": "MH"},
        inventory=[
            {"dataset_id": "mh", "domain": "MH", "name": "MH"},
            {"dataset_id": "dm", "domain": "DM", "name": "DM"},
        ],
        tables={
            "mh": [
                {
                    "USUBJID": ["S1", "S2", "S3"],
                    "MHENDTC": ["2024-02-03", "2024-02-01", "2024-02-03"],
                }
            ],
            "dm": [
                {
                    "USUBJID": ["S1", "S2"],
                    "RFSTDTC": ["2024-02-02", "2024-02-02"],
                }
            ],
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                finding(
                    "mh",
                    0,
                    values={
                        "MHENDTC": "2024-02-03",
                        "RFSTDTC": "2024-02-02",
                    },
                    matched={
                        "dataset_id": "dm",
                        "batch_ordinal": 0,
                        "row_in_batch": 0,
                        "global_row": 0,
                    },
                ),
            ],
        },
    ),
    "match.non_pivoted_relationship_shared_check_variable_names": Case(
        rule=rule(
            "  all:\n"
            "    - {name: VISITDY, operator: not_equal_to,"
            " value: TV.VISITDY}\n",
            outputs="[VISITDY, TV.VISITDY]",
            body="Match Datasets:\n  - Name: TV\n    Keys:\n      - VISITNUM\n",
        ),
        target={"dataset_id": "se", "domain": "SE"},
        inventory=[
            {"dataset_id": "se", "domain": "SE", "name": "SE"},
            {"dataset_id": "tv-id", "domain": "TV", "name": "TV"},
        ],
        tables={
            "se": [{"VISITNUM": [1, 2], "VISITDY": [5, 6]}],
            "tv-id": [{"VISITNUM": [1, 2], "VISITDY": [3, 6]}],
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                finding(
                    "se",
                    0,
                    values={"VISITDY": 5, "TV.VISITDY": 3},
                    matched={
                        "dataset_id": "tv-id",
                        "batch_ordinal": 0,
                        "row_in_batch": 0,
                        "global_row": 0,
                    },
                ),
            ],
        },
    ),
    "match.non_pivoted_relationship_non_matching_key_variable_names": Case(
        rule=rule(
            "  all:\n    - {name: SPEC, operator: exists}\n",
            body="Match Datasets:\n"
            "  - Name: BS\n"
            "    Keys:\n"
            "      - USUBJID\n"
            "      - Left: REFID\n"
            "        Right: BSREFID\n",
            domains="{Include: [RELSPEC]}",
        ),
        target={"dataset_id": "relspec", "domain": "RELSPEC"},
        inventory=[
            {"dataset_id": "relspec", "domain": "RELSPEC", "name": "RELSPEC"},
            {"dataset_id": "bs", "domain": "BS", "name": "BS"},
        ],
        tables={
            "relspec": [{"USUBJID": ["A"], "REFID": ["R1"], "SPEC": ["X"]}],
            "bs": [
                {
                    "USUBJID": ["A"],
                    "BSREFID": ["R2"],
                    "BSSPEC": ["X"],
                }
            ],
        },
        expected={
            "status": "succeeded",
            "outcome": "skip",
            "record_findings": [],
        },
    ),
    "match.non_pivoted_relationship_rel_spec_comparison": Case(
        rule=rule(
            "  all:\n    - {name: SPEC, operator: not_equal_to, value: BSSPEC}\n",
            body="Match Datasets:\n"
            "  - Name: BS\n"
            "    Keys:\n"
            "      - USUBJID\n"
            "      - Left: REFID\n"
            "        Right: BSREFID\n",
            domains="{Include: [RELSPEC]}",
            outputs="[SPEC, BSSPEC]",
        ),
        target={"dataset_id": "relspec", "domain": "RELSPEC"},
        inventory=[
            {"dataset_id": "relspec", "domain": "RELSPEC", "name": "RELSPEC"},
            {"dataset_id": "bs", "domain": "BS", "name": "BS"},
        ],
        tables={
            "relspec": [
                {
                    "USUBJID": ["S1", "S2", "S3"],
                    "REFID": ["R1", "R1", "R3"],
                    "SPEC": ["X", "Y", "Z"],
                }
            ],
            "bs": [
                {
                    "USUBJID": ["S1", "S2", "S3"],
                    "BSREFID": ["R1", "R2", "R3"],
                    "BSSPEC": ["Y", "Q", "Z"],
                }
            ],
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                finding(
                    "relspec",
                    0,
                    values={"SPEC": "X", "BSSPEC": "Y"},
                    matched={
                        "dataset_id": "bs",
                        "batch_ordinal": 0,
                        "row_in_batch": 0,
                        "global_row": 0,
                    },
                ),
            ],
        },
    ),
    "match.non_pivoted_relationship_left_join": Case(
        rule=rule(
            "  all:\n    - {name: K, operator: exists}\n",
            outputs="[K, RS.V]",
            body="Match Datasets:\n"
            "  - Name: RS\n"
            "    Keys:\n"
            "      - K\n"
            "    Join Type: left\n",
        ),
        target={"dataset_id": "l", "name": "L"},
        inventory=[
            {"dataset_id": "l", "name": "L"},
            {"dataset_id": "r", "name": "RS"},
        ],
        tables={
            "l": [
                {"K": ["A", "B"]},
                {"K": pa.array([], type=pa.string())},
                {"K": ["A", None, ""]},
            ],
            "r": [
                {"K": ["A"], "V": ["v0"]},
                {"K": ["C", "A"], "V": ["v1", "v2"]},
            ],
        },
        expected={
            "status": "succeeded",
            "outcome": "fail",
            "record_findings": [
                finding(
                    "l",
                    0,
                    values={"K": "A", "RS.V": "v0"},
                    matched={
                        "dataset_id": "r",
                        "batch_ordinal": 0,
                        "row_in_batch": 0,
                        "global_row": 0,
                    },
                ),
                finding(
                    "l",
                    0,
                    values={"K": "A", "RS.V": "v2"},
                    matched={
                        "dataset_id": "r",
                        "batch_ordinal": 1,
                        "row_in_batch": 1,
                        "global_row": 2,
                    },
                ),
                finding(
                    "l",
                    1,
                    values={"K": "B", "RS.V": None},
                    matched=None,
                ),
                finding(
                    "l",
                    2,
                    batch=2,
                    row=0,
                    values={"K": "A", "RS.V": "v0"},
                    matched={
                        "dataset_id": "r",
                        "batch_ordinal": 0,
                        "row_in_batch": 0,
                        "global_row": 0,
                    },
                ),
                finding(
                    "l",
                    2,
                    batch=2,
                    row=0,
                    values={"K": "A", "RS.V": "v2"},
                    matched={
                        "dataset_id": "r",
                        "batch_ordinal": 1,
                        "row_in_batch": 1,
                        "global_row": 2,
                    },
                ),
                finding(
                    "l",
                    3,
                    batch=2,
                    row=1,
                    values={"K": None, "RS.V": None},
                    matched=None,
                ),
                finding(
                    "l",
                    4,
                    batch=2,
                    row=2,
                    values={"K": "", "RS.V": None},
                    matched=None,
                ),
            ],
        },
    ),
}

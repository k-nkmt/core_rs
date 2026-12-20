"""Python API: `Variable Metadata Check against Library Metadata`
through `evaluate_rule`/`Rule.evaluate` with a `ReferenceData`
carrying `LibraryMetadata`, and the direct
`Plan.collect_library_variables` over a `pyarrow.Schema`."""

import json
import unittest

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    LibraryMetadata,
    Operator,
    ReferenceData,
    Rule,
    evaluate_rule,
)

# A small real-shaped SDTMIG: EC under Interventions (ECROUTE labelled
# "Route of Administration") and LB under Findings (VISITNUM declared
# `Num`); the linked model carries the Findings `--SEQ` wildcard.
IG_JSON = json.dumps(
    {
        "version": "3.4",
        "_links": {
            "self": {"href": "/mdr/sdtmig/3-4"},
            "model": {"href": "/mdr/sdtm/2-0"},
        },
        "classes": [
            {
                "name": "Interventions",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "EC",
                        "ordinal": "1",
                        "datasetVariables": [
                            {
                                "name": "ECROUTE",
                                "ordinal": "2",
                                "label": "Route of Administration",
                                "simpleDatatype": "Char",
                            },
                        ],
                    }
                ],
            },
            {
                "name": "Findings",
                "ordinal": "2",
                "datasets": [
                    {
                        "name": "LB",
                        "ordinal": "1",
                        "datasetVariables": [
                            {
                                "name": "VISITNUM",
                                "ordinal": "1",
                                "label": "Visit Number",
                                "simpleDatatype": "Num",
                            },
                            {
                                "name": "VISITDY",
                                "ordinal": "2",
                                "label": "Planned Study Day of Visit",
                                "simpleDatatype": "Num",
                            },
                        ],
                    }
                ],
            },
        ],
    }
)

MODEL_JSON = json.dumps(
    {
        "version": "2.0",
        "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
        "classes": [
            {
                "name": "Findings",
                "ordinal": "1",
                "classVariables": [
                    {
                        "name": "--SEQ",
                        "ordinal": "1",
                        "label": "Sequence Number",
                        "simpleDatatype": "Num",
                        "role": "Identifier",
                    }
                ],
            }
        ],
    }
)

CORE_1082_CHECK = """\
  all:
    - name: variable_data_type
      operator: not_equal_to
      value: library_variable_data_type
"""

CORE_1082_OUTPUTS = [
    "variable_name",
    "variable_data_type",
    "library_variable_data_type",
]


def library_yaml(sensitivity):
    return f"""\
Core: {{Id: LIBTEST, Version: "1", Status: Draft}}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Variable Metadata Check against Library Metadata
Sensitivity: {sensitivity}
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [ALL]}}
Outcome:
  Message: dtype mismatch
  Output Variables: {CORE_1082_OUTPUTS}
Check:
{CORE_1082_CHECK}"""


def lb_table():
    """A zero-row LB table: `VISITNUM`/`LBDURATION` text, `VISITDY`
    numeric, and the `domain` schema attribute."""
    schema = pa.schema(
        [
            pa.field("VISITNUM", pa.string()),
            pa.field("LBDURATION", pa.string()),
            pa.field("VISITDY", pa.float64()),
        ],
        metadata={b"domain": b"LB"},
    )
    return pa.Table.from_arrays(
        [pa.array([], type=field.type) for field in schema], schema=schema
    )


def library_check():
    return BooleanLogic.all(
        [
            Operator.not_equal_to(
                "variable_data_type", column="library_variable_data_type"
            )
        ]
    )


class LibraryRuleTest(unittest.TestCase):
    def setUp(self):
        self.library = LibraryMetadata.from_json(
            "sdtmig", "3.4", IG_JSON, model_json=MODEL_JSON
        )
        self.references = ReferenceData(library=self.library)

    def test_collect_library_variables(self):
        """Direct tags over a custom XY schema: numeric `XYSEQ`
        resolves `--SEQ` through the Findings class and matches its
        `Num`; `XYBRTHDT` stays unresolved."""
        schema = pa.schema([pa.field("XYSEQ", pa.int64())])
        outcome = (
            Operator.empty("library_variable_name")
            .collect_library_variables(
                schema,
                domain="XY",
                dataset_class="Findings",
                library=self.library,
            )
            .to_pylist()
        )
        # `empty` fails a row whose cell is empty — `pass` is a
        # resolved library name.
        self.assertEqual(outcome, ["pass"])

        schema = pa.schema(
            [pa.field("XYSEQ", pa.string()), pa.field("XYBRTHDT", pa.string())]
        )
        outcome = (
            library_check()
            .collect_library_variables(
                schema,
                domain="XY",
                dataset_class="Findings",
                library=self.library,
            )
            .to_pylist()
        )
        # XYSEQ joins --SEQ's Num (Char vs Num flags); XYBRTHDT's
        # library dtype is null — an absent-vs-present failure too.
        self.assertEqual(outcome, ["fail", "fail"])

        # Without the Findings class no model class is selected:
        # XYSEQ misses the `--SEQ` wildcard.
        outcome = (
            Operator.empty("library_variable_name")
            .collect_library_variables(schema, domain="XY", library=self.library)
            .to_pylist()
        )
        self.assertEqual(outcome, ["fail", "fail"])

    def test_yaml_and_programmatic_parity(self):
        """CORE-900001 shape: VISITNUM Char vs Num and unknown
        LBDURATION Char vs null; the YAML rule and the code-built
        `Rule` report identical findings."""
        yaml_result = evaluate_rule(
            library_yaml("Record"), [lb_table()], references=self.references
        )
        rule = Rule.variable_metadata_against_library(
            check=library_check(),
            message="dtype mismatch",
            sensitivity="record",
            output_variables=CORE_1082_OUTPUTS,
        )
        built_result = rule.evaluate([lb_table()], references=self.references)

        expected = [
            (
                "VISITNUM",
                1,
                {
                    "variable_name": "VISITNUM",
                    "variable_data_type": "Char",
                    "library_variable_data_type": "Num",
                },
            ),
            (
                "LBDURATION",
                2,
                {
                    "variable_name": "LBDURATION",
                    "variable_data_type": "Char",
                    "library_variable_data_type": None,
                },
            ),
        ]
        for result in (yaml_result, built_result):
            (report,) = result.reports
            self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
            findings = list(report.findings)
            self.assertEqual(len(findings), 2)
            for finding, (name, order, values) in zip(findings, expected):
                self.assertEqual(finding.variable_name, name)
                self.assertEqual(finding.variable_order_number, order)
                self.assertEqual(dict(finding.values), values)

    def test_missing_library_is_incomplete(self):
        """The same check without a `ReferenceData` library reports
        `incomplete` before the schema is read."""
        result = evaluate_rule(library_yaml("Record"), [lb_table()])
        (report,) = result.reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_library")


# Labels repeated across two IG domains: "Route" carries
# `XXROUTE`/`YYROUTE` (Findings XX/YY) as `Synonym Qualifier`,
# "Severity" carries `ADSEV` — the reduced CORE-900002 fixture.
LABEL_IG_JSON = json.dumps(
    {
        "version": "3.4",
        "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
        "classes": [
            {
                "name": "Findings",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "XX",
                        "ordinal": "1",
                        "datasetVariables": [
                            {
                                "name": "XXROUTE",
                                "ordinal": "1",
                                "label": "Route",
                                "role": "Synonym Qualifier",
                            }
                        ],
                    },
                    {
                        "name": "YY",
                        "ordinal": "2",
                        "datasetVariables": [
                            {
                                "name": "YYROUTE",
                                "ordinal": "1",
                                "label": "Route",
                                "role": "Synonym Qualifier",
                            }
                        ],
                    },
                ],
            },
            {
                "name": "Special Purpose",
                "ordinal": "2",
                "datasets": [
                    {
                        "name": "AD",
                        "ordinal": "1",
                        "datasetVariables": [
                            {
                                "name": "ADSEV",
                                "ordinal": "1",
                                "label": "Severity",
                                "role": "Synonym Qualifier",
                            }
                        ],
                    }
                ],
            },
        ],
    }
)

LABEL_RULE = """Core: {Id: LB-2122, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [FINDINGS]}
  Domains: {Include: [FA]}
Operations:
  - name: FATEST
    id: $roles
    operator: label_referenced_variable_metadata
  - name: FATEST
    attribute_name: name
    id: $names
    operator: label_referenced_variable_metadata
Outcome:
  Message: not a referenced variable
  Output Variables: [FATEST, FATESTCD]
Check:
  all:
    - any:
        - name: $roles
          operator: contains
          value: Record
          value_is_literal: true
        - name: $roles
          operator: contains
          value: Variable
          value_is_literal: true
        - name: $roles
          operator: contains
          value: Result
          value_is_literal: true
        - name: $roles
          operator: contains
          value: Grouping
          value_is_literal: true
        - name: $roles
          operator: contains
          value: Synonym Qualifier
          value_is_literal: true
    - name: FATESTCD
      operator: is_not_substring_of
      value: $names
"""


class LabelRuleTest(unittest.TestCase):
    """CORE-900002 shape: each row's label cell resolves the IG
    `role`/`name` lists sharing that exact label."""

    def test_label_rule_resolves_each_rows_list(self):
        table = pa.table(
            {
                "FATEST": ["Route", "Route", "Severity", "Severity", None],
                "FATESTCD": ["ROUTE", "SEV", "SEV", "ROUTE", "ZZZ"],
            },
            schema=pa.schema(
                [
                    pa.field("FATEST", pa.string()),
                    pa.field("FATESTCD", pa.string()),
                ],
                metadata={b"domain": b"FA", b"dataset_class": b"FINDINGS"},
            ),
        )
        references = ReferenceData(
            library=LibraryMetadata.from_json("sdtmig", "3.4", LABEL_IG_JSON)
        )
        result = evaluate_rule(LABEL_RULE, [table], references=references)
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(
            [dict(finding.values) for finding in report.findings],
            [
                {"FATEST": "Route", "FATESTCD": "SEV"},
                {"FATEST": "Severity", "FATESTCD": "ROUTE"},
            ],
        )

    def test_missing_library_is_incomplete(self):
        table = pa.table(
            {"FATEST": ["Route"], "FATESTCD": ["SEV"]},
            schema=pa.schema(
                [pa.field("FATEST", pa.string()), pa.field("FATESTCD", pa.string())],
                metadata={b"domain": b"FA", b"dataset_class": b"FINDINGS"},
            ),
        )
        result = evaluate_rule(LABEL_RULE, [table])
        (report,) = result.reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_library")


if __name__ == "__main__":
    unittest.main()

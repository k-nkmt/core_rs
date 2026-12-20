"""The standalone CDISC Library operations through the public
Python API: every `Operations.library*` wrapper routed over one
small real-shaped SDTMIG/model pair — Timing filtering, the
missing-model contract, and `ValueError`/`TypeError` boundaries."""

import json
import unittest

import pyarrow as pa

from core_rs import LibraryMetadata, Operations, ReferenceData, evaluate_rule

IG_JSON = json.dumps(
    {
        "version": "3-2",
        "_links": {
            "self": {"href": "/mdr/sdtmig/3-2"},
            "model": {"href": "/mdr/sdtm/2-0"},
        },
        "classes": [
            {
                "name": "Events",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "EC",
                        "ordinal": "3",
                        "label": "EC as collected",
                        "datasetVariables": [
                            {
                                "name": "ECROUTE",
                                "ordinal": "5",
                                "label": "Route of Administration",
                                "simpleDatatype": "Char",
                                "role": "Variable Qualifier",
                                "core": "Exp",
                            },
                            {
                                "name": "ECSEQ",
                                "ordinal": "4",
                                "label": "Sequence Number",
                                "simpleDatatype": "Num",
                                "role": "Record Qualifier",
                                "core": "Perm",
                            },
                            {
                                "name": "STUDYID",
                                "ordinal": "1",
                                "label": "Study Identifier",
                                "simpleDatatype": "Char",
                                "role": "Identifier",
                                "core": "Req",
                            },
                        ],
                    }
                ],
            },
            {
                "name": "Special-Purpose",
                "ordinal": "2",
                "datasets": [
                    {
                        "name": "DM",
                        "ordinal": "1",
                        "label": "Demographics",
                        "datasetVariables": [
                            {
                                "name": "DMROUTE",
                                "ordinal": "2",
                                "label": "Route of Administration",
                                "simpleDatatype": "Char",
                                "role": "Variable Qualifier",
                            }
                        ],
                    }
                ],
            },
        ],
    }
)

MODEL_JSON = json.dumps(
    {
        "version": "2-0",
        "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
        "classes": [
            {
                "name": "General Observations",
                "ordinal": "1",
                "classVariables": [
                    {
                        "name": "STUDYID",
                        "ordinal": "1",
                        "role": "Identifier",
                        "simpleDatatype": "Char",
                    },
                    {
                        "name": "USUBJID",
                        "ordinal": "2",
                        "role": "Identifier",
                        "simpleDatatype": "Char",
                    },
                    {
                        "name": "--DTC",
                        "ordinal": "4",
                        "role": "Timing",
                        "simpleDatatype": "Char",
                    },
                ],
            },
            {
                "name": "Events",
                "ordinal": "2",
                "classVariables": [
                    {
                        "name": "--SEQ",
                        "ordinal": "1",
                        "role": "Record Qualifier",
                        "simpleDatatype": "Num",
                        "core": "Req",
                    },
                    {
                        "name": "--DECOD",
                        "ordinal": "2",
                        "role": "Variable Qualifier",
                        "simpleDatatype": "Char",
                    },
                ],
            },
        ],
    }
)


class LibraryOperationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.library = LibraryMetadata.from_json(
            "sdtmig", "3-2", IG_JSON, model_json=MODEL_JSON
        )
        cls.no_model = LibraryMetadata.from_json("sdtmig", "3-2", IG_JSON)

    def test_domain_scalars(self):
        self.assertFalse(Operations.domain_is_custom(self.library, "EC"))
        self.assertTrue(Operations.domain_is_custom(self.library, "XY"))
        self.assertEqual(
            Operations.domain_label(self.library, "EC"), "EC as collected"
        )
        self.assertIsNone(Operations.domain_label(self.library, "XY"))

    def test_domain_lists(self):
        self.assertEqual(
            Operations.standard_domains(self.library, domain_class="Events"), ["EC"]
        )
        self.assertEqual(Operations.standard_domains(self.library), ["DM", "EC"])
        self.assertEqual(
            Operations.get_column_order_from_library(self.library, "EC"),
            ["STUDYID", "USUBJID", "ECSEQ", "ECDECOD", "ECROUTE", "ECDTC"],
        )

    def test_expected_and_required(self):
        self.assertEqual(
            Operations.expected_variables(self.library, "EC"), ["ECROUTE"]
        )
        self.assertEqual(
            Operations.required_variables(self.library, "EC", dataset_class="Events"),
            ["STUDYID", "USUBJID"],
        )
        self.assertEqual(
            Operations.required_variables(self.library, "XY", dataset_class="Events"),
            ["STUDYID", "USUBJID", "XYSEQ"],
        )

    def test_permissible_variables(self):
        self.assertEqual(
            Operations.permissible_variables(self.library, "EC", dataset_class="Events"),
            ["ECSEQ", "USUBJID", "ECDECOD", "ECDTC"],
        )
        self.assertEqual(
            Operations.permissible_variables(self.library, "XY", dataset_class="Events"),
            ["STUDYID", "USUBJID", "XYDECOD", "XYDTC"],
        )
        self.assertEqual(
            Operations.permissible_variables(self.no_model, "DM"), ["DMROUTE"]
        )

    def test_model_order_and_role_filter(self):
        expected = ["STUDYID", "USUBJID", "ECSEQ", "ECDECOD", "ECDTC"]
        self.assertEqual(
            Operations.get_model_column_order(
                self.library, "EC", dataset_class="Events"
            ),
            expected,
        )
        self.assertEqual(
            Operations.get_parent_model_column_order(
                self.library, "EC", parent_class="Events"
            ),
            expected,
        )
        self.assertEqual(
            Operations.get_model_filtered_variables(
                self.library,
                "EC",
                dataset_class="Events",
                key_name="role",
                key_value="Timing",
            ),
            ["ECDTC"],
        )

    def test_library_class_domains_exact_matching(self):
        self.assertEqual(Operations.get_library_class_domains(self.library), ["DM", "EC"])
        self.assertEqual(
            Operations.get_library_class_domains(self.library, domain_class="Events"),
            ["EC"],
        )
        self.assertEqual(
            Operations.get_library_class_domains(self.library, domain_class="EVENTS"),
            [],
        )
        self.assertEqual(
            Operations.get_library_class_domains(
                self.library, domain_class="Special-Purpose"
            ),
            ["DM"],
        )

    def test_related_domain_is_custom(self):
        self.assertTrue(Operations.related_domain_is_custom(self.library, "XX"))
        self.assertFalse(Operations.related_domain_is_custom(self.library, "EC"))
        with self.assertRaises(TypeError):
            Operations.related_domain_is_custom(self.library, 5)

    def test_variable_names_uses_ig_order_and_excludes_model_names(self):
        self.assertEqual(
            Operations.variable_names(self.library),
            ["DMROUTE", "STUDYID", "ECSEQ", "ECROUTE"],
        )

    def test_dataset_filtered_variables_intersect_schema_in_library_order(self):
        table = pa.table(
            {
                "ECDECOD": pa.array([None], type=pa.string()),
                "STUDYID": pa.array([None], type=pa.string()),
                "ECROUTE": pa.array([None], type=pa.string()),
                "ECDTC": pa.array([None], type=pa.string()),
            }
        )
        self.assertEqual(
            Operations.get_dataset_filtered_variables(
                self.library,
                table,
                "EC",
                dataset_class="Events",
                key_value="Variable Qualifier",
            ),
            ["ECROUTE", "ECDECOD"],
        )
        self.assertEqual(
            Operations.get_dataset_filtered_variables(
                self.library,
                table,
                "EC",
                dataset_class="Events",
                key_value="Timing",
            ),
            ["ECDTC"],
        )
        self.assertEqual(
            Operations.get_dataset_filtered_variables(
                self.library,
                table,
                "EC",
                dataset_class="Events",
                key_value="Identifier",
            ),
            ["STUDYID"],
        )

    def test_dataset_filtered_variables_signature_errors(self):
        table = pa.table({"ECROUTE": pa.array([None], type=pa.string())})
        with self.assertRaises(TypeError):
            Operations.get_dataset_filtered_variables(
                self.library, "not a table", "EC", key_value="Timing"
            )
        with self.assertRaises(TypeError):
            Operations.get_dataset_filtered_variables(
                self.library, table, "EC", key_value=5
            )

    def test_label_scan_repeats(self):
        self.assertEqual(
            Operations.label_referenced_variable_metadata(
                self.library, "Route of Administration"
            ),
            ["Variable Qualifier", "Variable Qualifier"],
        )
        self.assertEqual(
            Operations.label_referenced_variable_metadata(
                self.library, "Route of Administration", attribute_name="name"
            ),
            ["DMROUTE", "ECROUTE"],
        )

    def test_missing_model_raises_value_error(self):
        with self.assertRaises(ValueError):
            Operations.get_model_column_order(self.no_model, "EC")
        with self.assertRaises(ValueError):
            Operations.required_variables(self.no_model, "XY")
        with self.assertRaises(ValueError):
            Operations.permissible_variables(self.no_model, "XY")
        # An IG-known domain answers expected/permissible without the model.
        self.assertEqual(
            Operations.expected_variables(self.no_model, "EC"), ["ECROUTE"]
        )
        self.assertEqual(
            Operations.permissible_variables(self.no_model, "EC"), ["ECSEQ"]
        )

    def test_signature_errors(self):
        with self.assertRaises(TypeError):
            Operations.standard_domains("not a library")
        with self.assertRaises(ValueError):
            Operations.get_model_filtered_variables(
                self.library, "EC", key_name="bogus", key_value="x"
            )
        with self.assertRaises(ValueError):
            Operations.label_referenced_variable_metadata(
                self.library, "x", attribute_name="bogus"
            )


EXPECTED_RULE = """\
Core: {Id: LIBTEST, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Variable Metadata Check
Sensitivity: Dataset
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Operations:
  - id: $expected_variables
    operator: expected_variables
Outcome:
  Message: expected variable missing
  Output Variables: [$expected_variables]
Check:
  all:
    - name: variable_name
      operator: not_contains_all
      value: $expected_variables
"""


PERMISSIBLE_RULE = EXPECTED_RULE.replace(
    "expected_variables", "permissible_variables"
).replace("expected variable missing", "permissible variable missing")


def ec_table(names):
    """A zero-row EC table carrying only the named schema fields and
    the `domain` schema attribute — the collection check never loads
    rows."""
    schema = pa.schema(
        [pa.field(name, pa.string()) for name in names],
        metadata={b"domain": b"EC"},
    )
    return pa.Table.from_arrays(
        [pa.array([], type=field.type) for field in schema], schema=schema
    )


class LibraryCollectionRuleTests(unittest.TestCase):
    """The rule-bound Library list shape (`CORE-900002`): a
    `Variable Metadata Check` collection leaf compares the submitted
    schema names against the operation lists — no table rows."""

    @classmethod
    def setUpClass(cls):
        cls.references = ReferenceData(
            library=LibraryMetadata.from_json("sdtmig", "3-2", IG_JSON)
        )

    def test_expected_variables_collection(self):
        result = evaluate_rule(
            EXPECTED_RULE,
            [ec_table(["STUDYID", "ECSEQ"])],
            references=self.references,
        )
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(
            finding.values["$expected_variables"]["value"], ["ECROUTE"]
        )

        result = evaluate_rule(
            EXPECTED_RULE,
            [ec_table(["STUDYID", "ECSEQ", "ECROUTE"])],
            references=self.references,
        )
        (report,) = result.reports
        self.assertEqual(report.outcome, "pass")
        self.assertEqual(list(report.findings), [])

    def test_permissible_variables_collection(self):
        result = evaluate_rule(
            PERMISSIBLE_RULE,
            [ec_table(["STUDYID"])],
            references=self.references,
        )
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(
            finding.values["$permissible_variables"]["value"], ["ECSEQ"]
        )

        result = evaluate_rule(
            PERMISSIBLE_RULE,
            [ec_table(["STUDYID", "ECSEQ"])],
            references=self.references,
        )
        (report,) = result.reports
        self.assertEqual(report.outcome, "pass")
        self.assertEqual(list(report.findings), [])

    def test_missing_library_is_incomplete(self):
        result = evaluate_rule(EXPECTED_RULE, [ec_table(["STUDYID"])])
        (report,) = result.reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_library")


LABEL_RULE = """\
Core: {Id: LIBTEST, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [EC]}
Operations:
  - id: $label
    operator: domain_label
Outcome:
  Message: wrong label
  Output Variables: [ECSCAT, $label]
Check:
  all:
    - name: ECSCAT
      operator: not_equal_to_case_insensitive
      value: $label
"""


def ec_rows(values):
    """A one-column `ECSCAT` EC table — the `domain` schema
    attribute supplies the scalar's domain."""
    schema = pa.schema(
        [pa.field("ECSCAT", pa.string())], metadata={b"domain": b"EC"}
    )
    return pa.Table.from_arrays([pa.array(values, type=pa.string())], schema=schema)


class LibraryDomainScalarRuleTests(unittest.TestCase):
    """The rule-bound `domain_label` scalar (`CORE-900001`): the
    Library label binds the case-insensitive operand and projects
    as the `$label` text output."""

    @classmethod
    def setUpClass(cls):
        cls.references = ReferenceData(
            library=LibraryMetadata.from_json("sdtmig", "3-2", IG_JSON)
        )

    def test_domain_label_rule(self):
        result = evaluate_rule(
            LABEL_RULE, [ec_rows(["Wrong"])], references=self.references
        )
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(finding.values["ECSCAT"], "Wrong")
        self.assertEqual(finding.values["$label"], "EC as collected")

        result = evaluate_rule(
            LABEL_RULE,
            [ec_rows(["ec AS COLLECTED"])],
            references=self.references,
        )
        (report,) = result.reports
        self.assertEqual(report.outcome, "pass")


if __name__ == "__main__":
    unittest.main()

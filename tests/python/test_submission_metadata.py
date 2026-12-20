"""Submission metadata through the public Python API: `Variable
Metadata Check` over Arrow schema field attributes, `Dataset
Metadata Check` over `name`/`file_size`, the `record_count`-fed
scalar shape, and the standalone `Operations.dataset_names`/
`extract_metadata` — all reading schema metadata without
materializing rows."""

import unittest

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    Operations,
    Operator,
    Rule,
    evaluate_rule,
)
from core_rs import operations as ops


def metadata_yaml(rule_type, sensitivity, check, *, outputs="[]", operations=""):
    body = f"Operations:\n{operations}" if operations else ""
    return f"""\
Core: {{Id: METATEST, Version: "1", Status: Draft}}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: {rule_type}
Sensitivity: {sensitivity}
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [ALL]}}
{body}Outcome:
  Message: matched
  Output Variables: {outputs}
Check:
{check}"""


def named_table(name):
    """A zero-row table carrying only a `name` schema attribute."""
    return pa.table({"COL": pa.array([], type=pa.string())}).replace_schema_metadata(
        {b"name": name.encode()}
    )


def metadata_table(top_metadata, labels=None):
    """A zero-row table with top-level schema metadata plus `VAR{i}`
    fields whose `label` field metadata comes from `labels` (`None`
    leaves the attribute absent)."""
    fields = [
        pa.field(
            f"VAR{i}",
            pa.string(),
            metadata=None if label is None else {b"label": label},
        )
        for i, label in enumerate(labels or [])
    ] or [pa.field("COL", pa.string())]
    schema = pa.schema(fields, metadata=top_metadata)
    return pa.Table.from_arrays(
        [pa.chunked_array([pa.array([], type=field.type)]) for field in fields],
        schema=schema,
    )


class DatasetNamesTest(unittest.TestCase):
    def test_uppercases_and_deduplicates_in_first_occurrence_order(self):
        tables = [named_table(name) for name in ("TS", "ae", "AE", "EC", "SUPPEC")]
        self.assertEqual(
            Operations.dataset_names(tables), ["TS", "AE", "EC", "SUPPEC"]
        )

    def test_empty_and_missing_name(self):
        self.assertEqual(Operations.dataset_names([]), [])
        with self.assertRaises(ValueError):
            Operations.dataset_names([pa.table({"COL": []})])

    def test_type_errors(self):
        with self.assertRaises(TypeError):
            Operations.dataset_names("ts")
        with self.assertRaises(TypeError):
            Operations.dataset_names([{"name": "ts"}])


class ExtractMetadataTest(unittest.TestCase):
    def test_dataset_size_boundary_ints(self):
        for text in ("5368709120", "5368709121"):
            table = metadata_table({b"file_size": text.encode()})
            self.assertEqual(
                Operations.extract_metadata(table, name="dataset_size"),
                int(text),
            )

    def test_dataset_name_uppercases(self):
        table = metadata_table({b"name": b"ae"})
        self.assertEqual(
            Operations.extract_metadata(table, name="dataset_name"), "AE"
        )

    def test_malformed_and_missing_size_are_distinct(self):
        malformed = metadata_table({b"file_size": b"bogus"})
        missing = metadata_table({})
        with self.assertRaises(ValueError) as invalid:
            Operations.extract_metadata(malformed, name="dataset_size")
        with self.assertRaises(ValueError) as absent:
            Operations.extract_metadata(missing, name="dataset_size")
        self.assertNotEqual(str(invalid.exception), str(absent.exception))
        self.assertIn("decimal", str(invalid.exception))
        self.assertIn("missing", str(absent.exception))

    def test_undecodable_size_is_invalid_not_missing(self):
        table = metadata_table({b"file_size": b"\xff"})
        with self.assertRaises(ValueError) as raised:
            Operations.extract_metadata(table, name="dataset_size")
        self.assertIn("decimal", str(raised.exception))

    def test_unknown_attribute(self):
        with self.assertRaises(ValueError):
            Operations.extract_metadata(metadata_table({}), name="variable_name")

    def test_type_errors(self):
        with self.assertRaises(TypeError):
            Operations.extract_metadata("table", name="dataset_name")
        with self.assertRaises(TypeError):
            Operations.extract_metadata(metadata_table({}), name=1)


LABEL_CHECK = "  all:\n    - name: variable_label\n      operator: longer_than\n      value: 40\n"


def label_check_plan():
    return BooleanLogic.all([Operator.longer_than("variable_label", 40)])


def label_table():
    return metadata_table({b"name": b"lb"}, labels=[b"x" * 40, b"y" * 41, None])


class VariableMetadataTest(unittest.TestCase):
    def test_record_sensitivity_matches_yaml(self):
        yaml = metadata_yaml(
            "Variable Metadata Check",
            "Record",
            LABEL_CHECK,
            outputs="[variable_name]",
        )
        rule = Rule.variable_metadata(
            check=label_check_plan(),
            message="matched",
            sensitivity="record",
            output_variables=["variable_name"],
            rule_id="METATEST",
        )
        yaml_result = evaluate_rule(yaml, [label_table()])
        built_result = rule.evaluate([label_table()])
        self.assertEqual(yaml_result.status, "accepted")
        (report,) = built_result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(report.finding_count, 1)
        (finding,) = report.findings
        self.assertEqual(finding.variable_name, "VAR1")
        self.assertEqual(finding.variable_order_number, 2)
        self.assertEqual(finding.values["variable_name"], "VAR1")
        self.assertEqual(yaml_result.to_dict(), built_result.to_dict())

    def test_dataset_sensitivity_nests_variable_findings(self):
        rule = Rule.variable_metadata(
            check=label_check_plan(),
            message="matched",
            sensitivity="dataset",
            output_variables=["variable_name"],
        )
        (report,) = rule.evaluate([label_table()]).reports
        self.assertEqual(report.outcome, "fail")
        (finding,) = report.findings
        payload = finding.to_dict()
        self.assertEqual(payload["failing_row_numbers"], [])
        self.assertEqual(
            payload["variable_findings"],
            [
                {
                    "variable_name": "VAR1",
                    "variable_order_number": 2,
                    "values": {"variable_name": "VAR1"},
                }
            ],
        )


class UnrepresentableDtypeFallbackTest(unittest.TestCase):
    def test_list_view_table_keeps_attributes_and_labels(self):
        # A `list_view` dtype cannot cross the C schema interface;
        # the null-typed fallback must keep the attributes and
        # field labels the metadata rules read.
        field = pa.field(
            "VAR0", pa.list_view(pa.int32()), metadata={b"label": b"y" * 41}
        )
        schema = pa.schema([field], metadata={b"file_size": b"5368709121"})
        table = pa.Table.from_arrays(
            [pa.chunked_array([pa.array([], type=pa.list_view(pa.int32()))])],
            schema=schema,
        )
        size_rule = Rule.dataset_metadata(
            check=BooleanLogic.all(
                [Operator.greater_than("dataset_size", value=pa.scalar(5368709120))]
            ),
            message="too large",
            output_variables=["dataset_size"],
        )
        (report,) = size_rule.evaluate([table]).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(
            finding.values["dataset_size"]["value"], 5368709121
        )

        label_rule = Rule.variable_metadata(
            check=label_check_plan(),
            message="matched",
            sensitivity="record",
            output_variables=["variable_name"],
        )
        (report,) = label_rule.evaluate([table]).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(finding.variable_name, "VAR0")
        self.assertEqual(finding.values["variable_name"], "VAR0")


class DatasetMetadataTest(unittest.TestCase):
    def test_scalar_size_matches_yaml(self):
        yaml = metadata_yaml(
            "Dataset Metadata Check",
            "Dataset",
            "  all:\n    - name: dataset_size\n      operator: greater_than\n      value: 5368709120\n",
            outputs="[dataset_size]",
        )
        rule = Rule.dataset_metadata(
            check=BooleanLogic.all(
                [
                    Operator.greater_than(
                        "dataset_size", value=pa.scalar(5368709120)
                    )
                ]
            ),
            message="matched",
            output_variables=["dataset_size"],
            rule_id="METATEST",
        )
        table = metadata_table({b"name": b"ae", b"file_size": b"5368709121"})
        yaml_result = evaluate_rule(yaml, [table])
        built_result = rule.evaluate([table])
        self.assertEqual(yaml_result.status, "accepted")
        (report,) = built_result.reports
        self.assertEqual(report.outcome, "fail")
        (finding,) = report.findings
        self.assertEqual(finding.values["dataset_size"]["value"], 5368709121)
        self.assertEqual(yaml_result.to_dict(), built_result.to_dict())

    def test_zero_row_record_count(self):
        yaml = metadata_yaml(
            "Dataset Metadata Check",
            "Dataset",
            "  all:\n    - name: $records_in_dataset\n      operator: equal_to\n      value: 0\n",
            operations="  - id: $records_in_dataset\n    operator: record_count\n",
        )
        rule = Rule.dataset_metadata(
            check=BooleanLogic.all(
                [
                    Operator.equal_to(
                        "$records_in_dataset", value=pa.scalar(0)
                    )
                ]
            ),
            message="matched",
            rule_id="METATEST",
            operations=[ops.record_count("$records_in_dataset")],
        )
        table = pa.table({"AETERM": pa.array([], type=pa.string())})
        yaml_result = evaluate_rule(yaml, [table])
        built_result = rule.evaluate([table])
        (report,) = built_result.reports
        self.assertEqual(report.outcome, "fail")
        (finding,) = report.findings
        self.assertEqual(finding.values["$records_in_dataset"]["value"], 0)
        self.assertEqual(yaml_result.to_dict(), built_result.to_dict())


class MetadataRuleOperationsTest(unittest.TestCase):
    """`dataset_names` and `extract_metadata` inside rules — YAML and
    the code-built factories produce identical results."""

    def test_dataset_names_affix_leaf(self):
        yaml = metadata_yaml(
            "Dataset Metadata Check",
            "Dataset",
            "  all:\n    - name: dataset_name\n"
            "      operator: suffix_is_not_contained_by_case_insensitive\n"
            "      value: $names\n      suffix: 3\n",
            outputs="[$names]",
            operations="  - id: $names\n    operator: dataset_names\n",
        )
        rule = Rule.dataset_metadata(
            check=BooleanLogic.all(
                [
                    Operator.suffix_is_not_contained_by_case_insensitive(
                        "dataset_name", 3, set_id="$names"
                    )
                ]
            ),
            message="matched",
            operations=[ops.dataset_names("$names")],
            output_variables=["$names"],
            rule_id="METATEST",
        )
        tables = [named_table("TS"), named_table("SUPPREL")]
        yaml_result = evaluate_rule(yaml, tables)
        built_result = rule.evaluate(tables)
        self.assertEqual(yaml_result.status, "accepted")
        report = built_result.reports[1]
        self.assertEqual(report.outcome, "fail")
        (finding,) = report.findings
        self.assertEqual(
            finding.values["$names"]["value"], ["TS", "SUPPREL"]
        )
        self.assertEqual(yaml_result.to_dict(), built_result.to_dict())

    def test_record_sensitivity_with_single_dataset_names(self):
        # CORE-900001's reduced shape: `Sensitivity: Record` is
        # adopted only paired with exactly one `dataset_names`
        # operation — the report is still a dataset finding.
        yaml = metadata_yaml(
            "Dataset Metadata Check",
            "Record",
            "  all:\n"
            "    - name: dataset_name\n"
            "      operator: matches_regex\n"
            "      value: ^[A-Za-z]{2}[A-Za-z0-9]{1,2}$\n"
            "    - name: dataset_name\n"
            "      operator: not_prefix_matches_regex_case_insensitive\n"
            "      prefix: 2\n"
            "      value: (AP|FA)\n"
            "    - name: dataset_name\n"
            "      operator: prefix_is_not_contained_by_case_insensitive\n"
            "      prefix: 2\n"
            "      value: $list_dataset_names\n",
            outputs="[dataset_name, $list_dataset_names]",
            operations="  - id: $list_dataset_names\n    operator: dataset_names\n",
        )
        tables = [named_table(name) for name in ("DM", "DM1", "SE1", "APCM")]
        result = evaluate_rule(yaml, tables)
        self.assertEqual(result.status, "accepted")
        self.assertEqual(
            [report.outcome for report in result.reports],
            ["pass", "pass", "fail", "pass"],
        )
        (finding,) = result.reports[2].findings
        self.assertEqual(finding.values["dataset_name"]["value"], "SE1")
        self.assertEqual(
            finding.values["$list_dataset_names"]["value"],
            ["DM", "DM1", "SE1", "APCM"],
        )

    def test_extract_metadata_text_operand(self):
        yaml = metadata_yaml(
            "Record Data",
            "Record",
            "  all:\n    - name: RDOMAIN\n"
            "      operator: does_not_equal_string_part\n"
            "      regex: SUPP(..)\n      value: $dataset_name\n",
            outputs="[$dataset_name, RDOMAIN]",
            operations="  - id: $dataset_name\n"
            "    operator: extract_metadata\n    name: dataset_name\n",
        )
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.does_not_equal_string_part(
                        "RDOMAIN", "SUPP(..)", metadata_id="$dataset_name"
                    )
                ]
            ),
            message="matched",
            sensitivity="record",
            output_variables=["$dataset_name", "RDOMAIN"],
            rule_id="METATEST",
            operations=[
                ops.extract_metadata(
                    "$dataset_name", name="dataset_name"
                )
            ],
        )
        table = pa.table({"RDOMAIN": ["AE", "DM", ""]}).replace_schema_metadata(
            {b"name": b"suppae"}
        )
        yaml_result = evaluate_rule(yaml, [table])
        built_result = rule.evaluate([table])
        self.assertEqual(yaml_result.status, "accepted")
        (report,) = built_result.reports
        self.assertEqual(report.outcome, "fail")
        (finding,) = report.findings
        self.assertEqual(finding.row_number, 2)
        # The text scalar binds both the leaf operand and the `$id`
        # output, mixing with an ordinary column.
        self.assertEqual(finding.values["$dataset_name"], "SUPPAE")
        self.assertEqual(finding.values["RDOMAIN"], "DM")
        self.assertEqual(yaml_result.to_dict(), built_result.to_dict())

    def test_metadata_id_operand_validation(self):
        with self.assertRaises(ValueError):
            Operator.does_not_equal_string_part(
                "RDOMAIN", "SUPP(..)", value="x", metadata_id="$n"
            )
        with self.assertRaises(ValueError):
            Operator.does_not_equal_string_part(
                "RDOMAIN", "SUPP(..)", column="DS", metadata_id="$n"
            )
        with self.assertRaises(TypeError):
            Operator.does_not_equal_string_part(
                "RDOMAIN", "SUPP(..)", metadata_id=5
            )


if __name__ == "__main__":
    unittest.main()

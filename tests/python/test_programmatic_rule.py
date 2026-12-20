"""Public `Rule`/`Scope` construction and evaluation acceptance tests."""

import unittest
from decimal import Decimal

import pyarrow as pa

from core_rs import (
    BasicMatch,
    BooleanLogic,
    DomainCondition,
    LibraryMetadata,
    Operator,
    ReferenceData,
    Rule,
    Scope,
    evaluate_rule,
)
from core_rs import operations as ops

import test_relrec_matches as relrec
import test_supp_matches as supp
from case_runner import submission, table_with_attributes
from cases.helpers import rule as yaml_rule
from test_library_operations import IG_JSON


def _check():
    return BooleanLogic.all([Operator.equal_to("FLAG", value=pa.scalar(1))])


def _flag_rule(**kwargs) -> Rule:
    return Rule.record_data(
        check=_check(), message="matched", sensitivity="record", **kwargs
    )


def _flag_table() -> pa.Table:
    return pa.table({"FLAG": pa.array([0, 1])})


class ProgrammaticRule(unittest.TestCase):
    def test_keyword_signature_omitting_id(self):
        rule = _flag_rule()
        result = rule.evaluate([_flag_table()])
        self.assertIsNone(result.rule_id)
        self.assertEqual(result.sensitivity, "record")
        self.assertEqual(result.message, "matched")
        self.assertEqual(result.status, "accepted")
        (report,) = result.reports
        self.assertEqual(report.status, "succeeded")
        self.assertEqual(report.outcome, "fail")
        self.assertEqual([f.row_number for f in report.findings], [2])

    def test_to_dict_matches_equivalent_yaml(self):
        rule = _flag_rule(rule_id="SPEC-EXAMPLE")
        table = _flag_table()
        built = rule.evaluate([table]).to_dict()
        yaml = evaluate_rule(
            yaml_rule("  all:\n    - {name: FLAG, operator: equal_to, value: 1}\n"),
            [table],
        ).to_dict()
        self.assertEqual(built, yaml)

    def test_submission_order_exclusions_and_missing_class(self):
        scope = Scope(
            classes_include=["FINDINGS"],
            domains_include=["ALL"],
            domains_exclude=["QS"],
        )
        rule = _flag_rule(scope=scope)
        table = pa.table({"FLAG": pa.array([1])})
        result = rule.evaluate(
            [
                table_with_attributes(
                    table, domain="LB", dataset_class="FINDINGS"
                ),
                table_with_attributes(
                    table, domain="QS", dataset_class="FINDINGS"
                ),
                table_with_attributes(
                    table, domain="DM", dataset_class="SPECIAL PURPOSE"
                ),
                table_with_attributes(table),
            ]
        )
        self.assertEqual(result.status, "accepted")
        self.assertEqual(
            [(report.status, report.outcome) for report in result.reports],
            [
                ("succeeded", "fail"),
                ("succeeded", "skip"),
                ("succeeded", "skip"),
                ("succeeded", "skip"),
            ],
        )
        # The attribute-less table is a definite class exclusion.
        self.assertEqual(result.reports[3].diagnostic.code, "out_of_scope")
        self.assertEqual(result.reports[3].diagnostic.path, "Scope.Classes")
        self.assertEqual(result.reports[0].finding_count, 1)

    def test_submission_to_dict_matches_equivalent_yaml(self):
        scope = Scope(
            classes_include=["FINDINGS"],
            domains_include=["ALL"],
            domains_exclude=["QS"],
        )
        rule = _flag_rule(rule_id="SPEC-EXAMPLE", scope=scope)
        yaml = yaml_rule(
            "  all:\n    - {name: FLAG, operator: equal_to, value: 1}\n",
            classes="[FINDINGS]",
            domains="{Include: [ALL], Exclude: [QS]}",
        )
        table = _flag_table()
        tables = [
            table_with_attributes(table, domain="LB", dataset_class="FINDINGS"),
            table_with_attributes(table, domain="QS", dataset_class="FINDINGS"),
        ]
        self.assertEqual(
            rule.evaluate(tables).to_dict(),
            evaluate_rule(yaml, tables).to_dict(),
        )

    def test_extended_scope_selectors_with_schema_metadata(self):
        scope = Scope(
            classes_include=["ALL"],
            domains_include=["ALL"],
            subclasses_include=["ADVERSE EVENT"],
        )
        rule = _flag_rule(scope=scope)
        table = pa.table({"FLAG": pa.array([1])})
        result = rule.evaluate(
            [
                table_with_attributes(
                    table,
                    domain="AE",
                    dataset_class="FINDINGS",
                    subclass="ADVERSE EVENT",
                ),
                table_with_attributes(
                    table,
                    domain="LB",
                    dataset_class="FINDINGS",
                    subclass="TIME-TO-EVENT",
                ),
                table_with_attributes(table, domain="CM", dataset_class="FINDINGS"),
            ]
        )
        self.assertEqual(
            [(report.outcome, report.diagnostic and report.diagnostic.path) for report in result.reports],
            [
                ("fail", None),
                ("skip", "Scope.Subclasses"),
                ("skip", "Scope.Subclasses"),
            ],
        )

    def test_data_structures_datasets_and_dataset_or_domain_scope(self):
        table = pa.table({"FLAG": pa.array([1])})

        scope = Scope(
            data_structures_include=["SUBJECT LEVEL ANALYSIS DATASET"],
        )
        result = _flag_rule(scope=scope).evaluate(
            [
                table_with_attributes(
                    table,
                    domain="ADSL",
                    data_structure="SUBJECT LEVEL ANALYSIS DATASET",
                ),
                table_with_attributes(
                    table,
                    domain="ADAE",
                    data_structure="OCCURRENCE DATA STRUCTURE",
                ),
                table_with_attributes(table, domain="ADCM"),
            ]
        )
        self.assertEqual(
            [(report.outcome, report.diagnostic and report.diagnostic.path) for report in result.reports],
            [
                ("fail", None),
                ("skip", "Scope.Data Structures"),
                ("skip", "Scope.Data Structures"),
            ],
        )

        scope = Scope(
            classes_include=["ALL"],
            domains_include=["ALL"],
            datasets_include=["AE"],
        )
        result = _flag_rule(scope=scope).evaluate(
            [
                table_with_attributes(table, name="AE", domain="AE"),
                table_with_attributes(table, name="LB", domain="LB"),
            ]
        )
        self.assertEqual(
            [(report.outcome, report.diagnostic and report.diagnostic.path) for report in result.reports],
            [("fail", None), ("skip", "Scope.Datasets")],
        )

        # `dataset_or_domain_include` matches the itemGroupOID metadata.
        scope = Scope(
            classes_include=["ALL"],
            domains_include=["ALL"],
            dataset_or_domain_include=["IGAE"],
        )
        result = _flag_rule(scope=scope).evaluate(
            [
                table_with_attributes(table, domain="AE", item_group_oid="IGAE"),
                table_with_attributes(table, domain="LB", item_group_oid="IGLB"),
                table_with_attributes(table, domain="CM"),
            ]
        )
        self.assertEqual(
            [(report.outcome, report.diagnostic and report.diagnostic.path) for report in result.reports],
            [
                ("fail", None),
                ("skip", "Scope.Dataset or Domain or Item Group"),
                ("skip", "Scope.Dataset or Domain or Item Group"),
            ],
        )

    def test_extended_scope_to_dict_matches_equivalent_yaml(self):
        scope = Scope(
            classes_include=["ALL"],
            domains_include=["ALL"],
            subclasses_exclude=["TIME-TO-EVENT"],
            datasets_include=["ALL"],
            dataset_or_domain_exclude=["CM"],
        )
        rule = _flag_rule(rule_id="SPEC-EXAMPLE", scope=scope)
        yaml = f"""\
Core: {{Id: SPEC-EXAMPLE, Status: Draft, Version: "1"}}
Description: Run a small specification example.
Authorities:
  - Organization: Example
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {{Include: [ALL]}}
  Domains: {{Include: [ALL]}}
  Subclasses: {{Exclude: [TIME-TO-EVENT]}}
  Datasets: {{Include: [ALL]}}
  Dataset or Domain or Item Group: {{Exclude: [CM]}}
Outcome:
  Message: matched
Check:
  all:
    - {{name: FLAG, operator: equal_to, value: 1}}
"""
        table = _flag_table()
        tables = [table_with_attributes(table, domain="AE")]
        self.assertEqual(
            rule.evaluate(tables).to_dict(),
            evaluate_rule(yaml, tables).to_dict(),
        )

    def test_dataset_sensitivity_and_ordered_outputs(self):
        rule = Rule.record_data(
            check=_check(),
            message="matched",
            sensitivity="dataset",
            output_variables=("TEXT",),
        )
        table = pa.table(
            {
                "FLAG": pa.array([0, 1, 1]),
                "TEXT": pa.array(["a", "b", "c"]),
            }
        )
        (report,) = rule.evaluate([table]).reports
        self.assertEqual(report.outcome, "fail")
        (finding,) = report.findings
        self.assertEqual(finding.failing_row_numbers, (2, 3))
        self.assertEqual(finding.values["TEXT"]["value"], "a, b, c")

    def test_argument_type_and_sensitivity_errors(self):
        check = _check()
        with self.assertRaises(TypeError):
            Rule.record_data(check="not a plan", message="m", sensitivity="record")
        with self.assertRaises(TypeError):
            Rule.record_data(check=check, message=42, sensitivity="record")
        with self.assertRaises(TypeError):
            Rule.record_data(check=check, message="m", sensitivity=42)
        with self.assertRaises(ValueError):
            Rule.record_data(check=check, message="m", sensitivity="bogus")
        with self.assertRaises(TypeError):
            _flag_rule(scope="FINDINGS")
        with self.assertRaises(TypeError):
            _flag_rule(output_variables="FLAG")
        with self.assertRaises(TypeError):
            _flag_rule(rule_id=42)
        with self.assertRaises(ValueError):
            Scope(classes_include=["FINDINGS"], classes_exclude=["ALL"])
        with self.assertRaises(TypeError):
            Scope(classes_include="FINDINGS")
        with self.assertRaises(TypeError):
            _flag_rule().evaluate("not a table")
        with self.assertRaises(TypeError):
            _flag_rule().evaluate({"lb": _flag_table()})
        with self.assertRaises(TypeError):
            _flag_rule().evaluate([_flag_table(), "not a table"])
        with self.assertRaises(TypeError):
            Rule()

    def test_empty_submission_is_accepted(self):
        result = _flag_rule().evaluate([])
        self.assertEqual(result.status, "accepted")
        self.assertEqual(result.reports, ())

    def test_definition_errors_report_not_raise(self):
        leaf = Rule.record_data(
            check=Operator.equal_to("FLAG", value=pa.scalar(1)),
            message="m",
            sensitivity="record",
        )
        result = leaf.evaluate([_flag_table()])
        self.assertEqual(result.status, "error")
        self.assertEqual(result.diagnostic.code, "invalid_definition")
        self.assertIsNone(result.diagnostic.line)
        self.assertIsNone(result.diagnostic.column)
        self.assertEqual(result.reports, ())


def _presence_check():
    return DomainCondition.all(
        [DomainCondition.exists("MS"), DomainCondition.not_exists("MB")]
    )


def _presence_rule(**kwargs) -> Rule:
    kwargs.setdefault("check", _presence_check())
    kwargs.setdefault("message", "The MB dataset must be present.")
    kwargs.setdefault("output_variables", ["MS", "MB"])
    kwargs.setdefault(
        "scope",
        Scope(classes_include=["FINDINGS"], domains_include=["MS"]),
    )
    return Rule.domain_presence(**kwargs)


def _domain_table(domain: str, **attributes) -> pa.Table:
    attributes.setdefault("file_name", f"{domain.lower()}.xpt")
    table = pa.table({"DOMAIN": pa.array([], type=pa.string())})
    return table_with_attributes(table, domain=domain, **attributes)


def _match_submission():
    dm = table_with_attributes(
        pa.table(
            {
                "USUBJID": pa.array(["01", "02"]),
                "DTHFL": pa.array(["N", "Y"]),
            }
        ),
        domain="DM",
        dataset_class="SPECIAL PURPOSE",
    )
    ss = table_with_attributes(
        pa.table(
            {
                "USUBJID": pa.array(["01", "02"]),
                "SSSTRESC": pa.array(["DEAD", "ALIVE"]),
            }
        ),
        name="SS",
        domain="SS",
    )
    return [dm, ss]


def _match_rule(**kwargs) -> Rule:
    kwargs.setdefault(
        "check",
        BooleanLogic.all(
            [
                Operator.equal_to("SSSTRESC", value=pa.scalar("DEAD")),
                Operator.not_equal_to("DTHFL", value=pa.scalar("Y")),
            ]
        ),
    )
    kwargs.setdefault("message", "matched")
    kwargs.setdefault("sensitivity", "record")
    kwargs.setdefault(
        "scope",
        Scope(classes_include=["SPECIAL PURPOSE"], domains_include=["DM"]),
    )
    return Rule.record_data(**kwargs)


class DomainPresenceRule(unittest.TestCase):
    def test_domain_presence_evaluation(self):
        result = _presence_rule().evaluate(
            [_domain_table("MS", dataset_class="FINDINGS")]
        )
        (report,) = result.reports
        self.assertEqual(report.outcome, "fail")
        self.assertEqual(result.sensitivity, "dataset")
        (finding,) = report.findings
        self.assertEqual(finding.values["MS"]["value"], "ms.xpt")
        self.assertIsNone(finding.values["MB"]["value"])

        result = _presence_rule().evaluate(
            [
                _domain_table("MS", dataset_class="FINDINGS"),
                _domain_table("MB", dataset_class="FINDINGS"),
            ]
        )
        self.assertEqual(result.reports[0].outcome, "pass")
        self.assertEqual(result.reports[0].findings, ())

    def test_domain_presence_argument_shapes(self):
        with self.assertRaises(TypeError):
            Rule.domain_presence(check=_check(), message="m")
        with self.assertRaises(TypeError):
            Rule.domain_presence(check="all", message="m")
        with self.assertRaises(TypeError):
            _presence_rule(message=42)
        with self.assertRaises(TypeError):
            _presence_rule(scope="FINDINGS")
        with self.assertRaises(TypeError):
            _presence_rule(output_variables="MS")
        with self.assertRaises(TypeError):
            DomainCondition.all("MS")
        with self.assertRaises(TypeError):
            DomainCondition.all([_check()])
        with self.assertRaises(TypeError):
            DomainCondition.exists(5)
        with self.assertRaises(TypeError):
            DomainCondition.not_("MS")

    def test_domain_definition_errors_report_not_raise(self):
        leaf = Rule.domain_presence(
            check=DomainCondition.exists("MS"), message="m"
        )
        self.assertEqual(leaf.evaluate([]).status, "error")
        empty = Rule.domain_presence(
            check=DomainCondition.all([]), message="m"
        )
        self.assertEqual(empty.evaluate([]).status, "error")


class TypedRuleConstructorSurface(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.references = ReferenceData(
            library=LibraryMetadata.from_json("sdtmig", "3-2", IG_JSON)
        )

    def test_domain_is_custom_operation_with_and_without_library(self):
        operation = ops.domain_is_custom("$custom")
        rule = Rule.record_data(
            check=BooleanLogic.all([
                Operator.equal_to(operation, value=pa.scalar(True)),
                Operator.not_exists("STUDYID"),
            ]),
            message="Custom domain is missing STUDYID",
            sensitivity="dataset",
            operations=[operation],
            output_variables=["dataset_name", operation],
        )
        table = pa.table({"dataset_name": ["physical column value"]})
        xy = table_with_attributes(table, name="xy_submit", domain="XY")
        ec = table_with_attributes(table, name="ec", domain="EC")
        complete_xy = xy.append_column("STUDYID", pa.array(["S1"]))
        result = rule.evaluate([xy, ec, complete_xy], references=self.references)
        self.assertEqual(result.status, "accepted")
        custom, standard, complete = result.reports
        self.assertEqual((custom.status, custom.outcome), ("succeeded", "fail"))
        (finding,) = custom.findings
        self.assertEqual(finding.failing_row_numbers, ())
        self.assertEqual(
            finding.values,
            {
                "dataset_name": {"value": "XY_SUBMIT", "source_input_index": 0},
                "$custom": {"value": True, "source_input_index": None},
            },
        )
        self.assertIs(finding.values["$custom"]["value"], True)
        for report in (standard, complete):
            self.assertEqual((report.status, report.outcome), ("succeeded", "pass"))
            self.assertEqual(report.findings, ())

        result = rule.evaluate([xy])
        self.assertEqual(result.status, "accepted")
        (report,) = result.reports
        self.assertEqual(report.status, "incomplete")
        self.assertIsNone(report.outcome)
        self.assertEqual(report.diagnostic.code, "missing_library")
        self.assertEqual(report.diagnostic.path, "Operations[0]")
        self.assertEqual(report.findings, ())

    def test_variable_metadata_constructor_evaluates_domain_is_custom(self):
        operation = ops.domain_is_custom("$custom")
        rule = Rule.variable_metadata(
            check=BooleanLogic.all([
                Operator.equal_to(operation, value=pa.scalar(True)),
                Operator.equal_to("variable_name", value=pa.scalar("FLAG")),
            ]),
            message="metadata",
            sensitivity="record",
            operations=[operation],
            output_variables=["variable_name"],
        )
        table = pa.table({"X": [1], "FLAG": [0]})
        result = rule.evaluate(
            [
                table_with_attributes(table, domain="XY"),
                table_with_attributes(table, domain="EC"),
            ],
            references=self.references,
        )
        self.assertEqual(result.status, "accepted")
        custom, standard = result.reports
        self.assertEqual((custom.status, custom.outcome), ("succeeded", "fail"))
        (finding,) = custom.findings
        self.assertEqual(finding.variable_order_number, 2)
        self.assertEqual(finding.values, {"variable_name": "FLAG"})
        self.assertEqual((standard.status, standard.outcome), ("succeeded", "pass"))
        self.assertEqual(standard.findings, ())

    def test_domain_label_programmatic_output_matches_yaml(self):
        operation = ops.domain_label("$label")
        yaml = yaml_rule(
            "  all:\n    - {name: ECSCAT, operator: empty}\n",
            domains="{Include: [EC]}",
            outputs="[ECSCAT, $label]",
            body="Operations:\n  - {id: $label, operator: domain_label}\n",
        )
        rule = Rule.record_data(
            check=BooleanLogic.all([Operator.empty("ECSCAT")]),
            message="matched",
            sensitivity="record",
            rule_id="SPEC-EXAMPLE",
            scope=Scope(domains_include=["EC"]),
            output_variables=["ECSCAT", operation],
            operations=[operation],
        )
        table = table_with_attributes(
            pa.table({"ECSCAT": pa.array([None], type=pa.string())}), domain="EC"
        )
        self.assertEqual(
            rule.evaluate([table], references=self.references).to_dict(),
            evaluate_rule(yaml, [table], references=self.references).to_dict(),
        )

    def test_expected_variables_programmatic_membership_matches_yaml(self):
        yaml = """\
Core: {Id: SPEC-EXAMPLE, Version: \"1\", Status: Draft}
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
  Message: unexpected variable
  Output Variables: [$expected_variables]
Check:
  all:
    - name: variable_name
      operator: is_not_contained_by
      value: $expected_variables
"""
        operation = ops.expected_variables("$expected_variables")
        rule = Rule.variable_metadata(
            check=BooleanLogic.all(
                [Operator.is_not_contained_by("variable_name", set_id=operation)]
            ),
            message="unexpected variable",
            sensitivity="dataset",
            rule_id="SPEC-EXAMPLE",
            output_variables=[operation],
            operations=[operation],
        )
        schema = pa.schema(
            [pa.field(name, pa.string()) for name in ["STUDYID", "ECSEQ"]],
            metadata={b"domain": b"EC"},
        )
        table = pa.Table.from_arrays(
            [pa.array([], type=field.type) for field in schema], schema=schema
        )
        self.assertEqual(
            rule.evaluate([table], references=self.references).to_dict(),
            evaluate_rule(yaml, [table], references=self.references).to_dict(),
        )

    def test_permissible_variables_programmatic_membership_matches_yaml(self):
        yaml = """\
Core: {Id: SPEC-EXAMPLE, Version: \"1\", Status: Draft}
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
  - id: $permissible_variables
    operator: permissible_variables
Outcome:
  Message: impermissible variable
  Output Variables: [$permissible_variables]
Check:
  all:
    - name: variable_name
      operator: is_not_contained_by
      value: $permissible_variables
"""
        operation = ops.permissible_variables("$permissible_variables")
        rule = Rule.variable_metadata(
            check=BooleanLogic.all(
                [Operator.is_not_contained_by("variable_name", set_id=operation)]
            ),
            message="impermissible variable",
            sensitivity="dataset",
            rule_id="SPEC-EXAMPLE",
            output_variables=[operation],
            operations=[operation],
        )
        schema = pa.schema(
            [pa.field("STUDYID", pa.string())], metadata={b"domain": b"EC"}
        )
        table = pa.Table.from_arrays(
            [pa.array([], type=field.type) for field in schema], schema=schema
        )
        built = rule.evaluate([table], references=self.references)
        (report,) = built.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(
            finding.values["$permissible_variables"]["value"], ["ECSEQ"]
        )
        self.assertEqual(
            built.to_dict(),
            evaluate_rule(yaml, [table], references=self.references).to_dict(),
        )

    def test_related_custom_and_library_class_domains_match_yaml(self):
        yaml = """\
Core: {Id: SPEC-EXAMPLE, Version: \"1\", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Operations:
  - id: $related_custom
    operator: related_domain_is_custom
  - id: $events_domains
    operator: get_library_class_domains
    domain_class: Events
Outcome:
  Message: custom related domain
  Output Variables: [$events_domains]
Check:
  all:
    - name: $related_custom
      operator: equal_to
      value: true
"""
        related_custom = ops.related_domain_is_custom("$related_custom")
        events_domains = ops.get_library_class_domains(
            "$events_domains", domain_class="Events"
        )
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.equal_to(related_custom, value=pa.scalar(True))]
            ),
            message="custom related domain",
            sensitivity="record",
            rule_id="SPEC-EXAMPLE",
            output_variables=[events_domains],
            operations=[related_custom, events_domains],
        )
        schema = pa.schema(
            [pa.field("V", pa.string())],
            metadata={b"domain": b"SUPPXX", b"parent_domain": b"XX"},
        )
        table = pa.Table.from_arrays(
            [pa.array(["x"], type=pa.string())], schema=schema
        )
        built = rule.evaluate([table], references=self.references)
        (report,) = built.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(
            built.to_dict()["reports"][0]["findings"][0]["values"]["$events_domains"],
            ["EC"],
        )
        self.assertEqual(
            built.to_dict(),
            evaluate_rule(yaml, [table], references=self.references).to_dict(),
        )

    def test_dataset_variable_lists_programmatic_membership_matches_yaml(self):
        yaml = """\
Core: {Id: SPEC-EXAMPLE, Version: \"1\", Status: Draft}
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
  - id: $all_variables
    operator: variable_names
  - id: $timing_variables
    operator: get_dataset_filtered_variables
    key_name: role
    key_value: Timing
Outcome:
  Message: unexpected variable
  Output Variables: [$all_variables, $timing_variables]
Check:
  any:
    - name: variable_name
      operator: is_not_contained_by
      value: $all_variables
    - name: variable_name
      operator: is_contained_by
      value: $timing_variables
"""
        all_variables = ops.variable_names("$all_variables")
        timing_variables = ops.get_dataset_filtered_variables(
            "$timing_variables", key_value="Timing"
        )
        rule = Rule.variable_metadata(
            check=BooleanLogic.any(
                [
                    Operator.is_not_contained_by(
                        "variable_name", set_id=all_variables
                    ),
                    Operator.is_contained_by("variable_name", set_id=timing_variables),
                ]
            ),
            message="unexpected variable",
            sensitivity="dataset",
            rule_id="SPEC-EXAMPLE",
            output_variables=[all_variables, timing_variables],
            operations=[all_variables, timing_variables],
        )
        schema = pa.schema(
            [pa.field("ECDTC", pa.string()), pa.field("ZZONLY", pa.string())],
            metadata={b"domain": b"EC"},
        )
        table = pa.Table.from_arrays(
            [pa.array([], type=field.type) for field in schema], schema=schema
        )
        built = rule.evaluate([table], references=self.references)
        self.assertEqual(
            built.to_dict(),
            evaluate_rule(yaml, [table], references=self.references).to_dict(),
        )

    def test_domain_is_custom_argument_type(self):
        with self.assertRaises(TypeError):
            ops.domain_is_custom(5)

    def test_dataset_contents_against_define_constructor_accepts_operations(self):
        rule = Rule.dataset_contents_against_define(
            check=_check(),
            message="contents",
            sensitivity="dataset",
            operations=[ops.domain_is_custom("$custom")],
        )
        self.assertIsInstance(rule, Rule)


class BasicMatchRule(unittest.TestCase):
    def test_basic_match_evaluation(self):
        rule = _match_rule(
            basic_match=BasicMatch("SS", [("USUBJID", "USUBJID")]),
            output_variables=["DTHFL", "SSSTRESC"],
        )
        result = rule.evaluate(_match_submission())
        report, excluded = result.reports
        self.assertEqual(report.outcome, "fail")
        self.assertEqual(excluded.outcome, "skip")
        (finding,) = report.findings
        self.assertEqual(finding.row_number, 1)
        self.assertEqual(finding.values["DTHFL"], "N")
        self.assertEqual(finding.values["SSSTRESC"], "DEAD")

    def test_left_join_unmatched_rows(self):
        left = table_with_attributes(
            pa.table({"K": pa.array(["01", "02"])}),
            domain="DM",
            dataset_class="SPECIAL PURPOSE",
        )
        right = table_with_attributes(
            pa.table({"K": pa.array(["01"]), "V": pa.array(["x"])}),
            name="RS",
            domain="RS",
        )
        rule = _match_rule(
            check=BooleanLogic.all([Operator.exists("K")]),
            basic_match=BasicMatch("RS", [("K", "K")], join="left"),
            output_variables=["K", "RS.V"],
        )
        result = rule.evaluate([left, right])
        report, excluded = result.reports
        self.assertEqual(report.outcome, "fail")
        self.assertEqual(excluded.outcome, "skip")
        matched_row, unmatched_row = report.findings
        self.assertEqual(matched_row.row_number, 1)
        self.assertEqual(matched_row.values["K"], "01")
        self.assertEqual(matched_row.values["RS.V"], "x")
        self.assertEqual(unmatched_row.row_number, 2)
        self.assertEqual(unmatched_row.values["K"], "02")
        self.assertIsNone(unmatched_row.values["RS.V"])

    def test_basic_match_argument_shapes(self):
        with self.assertRaises(TypeError):
            BasicMatch(5, [("A", "A")])
        with self.assertRaises(TypeError):
            BasicMatch("SS", "USUBJID")
        with self.assertRaises(TypeError):
            BasicMatch("SS", ["USUBJID"])
        with self.assertRaises(TypeError):
            BasicMatch("SS", [("USUBJID",)])
        with self.assertRaises(TypeError):
            BasicMatch("SS", [("USUBJID", 1)])
        with self.assertRaises(TypeError):
            BasicMatch("SS", [("USUBJID", "USUBJID")], join=5)
        with self.assertRaises(ValueError):
            BasicMatch("SS", [("USUBJID", "USUBJID")], join="right")
        with self.assertRaises(TypeError):
            _match_rule(basic_match="SS")

    def test_relrec_constructor_finds_mismatched_linked_pc_row(self):
        tables = submission(
            {
                "pp-id": relrec.pp_table(),
                "pc-id": relrec.pc_table(),
                "relrec-id": relrec.relrec_table(),
            },
            relrec.PP,
            relrec.PC,
            relrec.RELREC,
        )
        for wildcard, right_column in (
            (None, "RELREC.**TEST"),
            ("PC", "RELREC.PCTEST"),
        ):
            with self.subTest(wildcard=wildcard):
                match = (
                    BasicMatch.relrec()
                    if wildcard is None
                    else BasicMatch.relrec(wildcard=wildcard)
                )
                result = Rule.record_data(
                    check=BooleanLogic.all([
                        Operator.non_empty("PPCAT"),
                        Operator.not_equal_to("PPCAT", column=right_column),
                    ]),
                    message="PPCAT does not match the related PCTEST",
                    sensitivity="record",
                    output_variables=["PPCAT", right_column],
                    scope=Scope(domains_include=["PP"]),
                    basic_match=match,
                ).evaluate(tables)
                self.assertEqual(result.status, "accepted")
                pp, pc, relation = result.reports
                self.assertEqual((pp.status, pp.outcome), ("succeeded", "fail"))
                (finding,) = pp.findings
                self.assertEqual(finding.row_number, 1)
                self.assertEqual(
                    finding.values,
                    {"PPCAT": "DRUGX", right_column: "StudyDrug"},
                )
                for report in (pc, relation):
                    self.assertEqual(report.outcome, "skip")
                    self.assertEqual(report.findings, ())

    def test_supplemental_constructor_finds_ae_row_without_linked_flag(self):
        tables = submission(
            {
                "ae-id": supp.ae_table(),
                "suppae-id": supp.supp_table([
                    ("S1", "01", "AE", "AETRTEM", "Y", "AESEQ", "01.0"),
                    ("S1", "99", "AE", "AETRTEM", "Y", None, None),
                ]),
            },
            supp.AE,
            {**supp.SUPPAE, "domain": "SUPPAE"},
        )
        result = Rule.record_data(
            check=BooleanLogic.all([
                Operator.non_empty("AETERM"),
                BooleanLogic.any([
                    Operator.not_exists("AETRTEM"),
                    Operator.empty("AETRTEM"),
                ]),
            ]),
            message="Missing treatment-emergent flag",
            sensitivity="record",
            output_variables=["AETERM", "AESTDTC", "AETRTEM"],
            scope=Scope(domains_include=["AE"]),
            basic_match=BasicMatch.supplemental("SUPPAE"),
        ).evaluate(tables)
        self.assertEqual(result.status, "accepted")
        ae, suppae = result.reports
        self.assertEqual((ae.status, ae.outcome), ("succeeded", "fail"))
        (finding,) = ae.findings
        self.assertEqual(finding.row_number, 2)
        self.assertEqual(
            finding.values,
            {"AETERM": "NAUSEA", "AESTDTC": "2020-01-02", "AETRTEM": None},
        )
        self.assertEqual(suppae.outcome, "skip")
        self.assertEqual(suppae.findings, ())

    def test_relrec_and_supplemental_argument_types(self):
        with self.assertRaises(TypeError):
            BasicMatch.relrec(wildcard=5)
        with self.assertRaises(TypeError):
            BasicMatch.supplemental(5)

    def test_empty_keys_report_unsupported(self):
        rule = _match_rule(basic_match=BasicMatch("SS", []))
        result = rule.evaluate(_match_submission())
        self.assertEqual(result.status, "unsupported")
        self.assertEqual(result.diagnostic.code, "unsupported_definition")
        self.assertEqual(result.diagnostic.path, "Match Datasets[0].Keys")

    def test_comparison_reports_left_column_first(self):
        left = table_with_attributes(
            pa.table({"K": ["01"], "L": [True]}), domain="DM"
        )
        right = table_with_attributes(
            pa.table({"K": ["01"], "R": [True]}), name="AE", domain="AE"
        )
        rule = Rule.record_data(
            check=BooleanLogic.all([Operator.equal_to("L", column="AE.R")]),
            message="matched",
            sensitivity="record",
            scope=Scope(domains_include=["DM"]),
            basic_match=BasicMatch("AE", [("K", "K")]),
        )
        yaml = yaml_rule(
            "  all:\n    - {name: L, operator: equal_to, value: AE.R}\n",
            domains="{Include: [DM]}",
            body="Match Datasets:\n  - Name: AE\n    Keys: [K]\n",
        )
        for result in (
            rule.evaluate([left, right]),
            evaluate_rule(yaml, [left, right]),
        ):
            diagnostic = result.reports[0].diagnostic
            self.assertEqual(diagnostic.code, "evaluation_error")
            self.assertIn('joined column "L"', diagnostic.message)


def _count_rule(**kwargs) -> Rule:
    kwargs.setdefault(
        "check",
        BooleanLogic.all(
            [
                Operator.equal_to("$trt_count", value=pa.scalar(1)),
                Operator.less_than("$randqt_count", value=pa.scalar(1)),
            ]
        ),
    )
    kwargs.setdefault("message", "matched")
    kwargs.setdefault("sensitivity", "dataset")
    kwargs.setdefault(
        "operations",
        [
            ops.record_count(
                "$trt_count", name="TSPARMCD", filter={"TSPARMCD": "TRT"}
            ),
            ops.record_count(
                "$randqt_count", name="TSPARMCD", filter={"TSPARMCD": "RANDQT"}
            ),
        ],
    )
    return Rule.record_data(**kwargs)


def _set_rule(**kwargs) -> Rule:
    kwargs.setdefault(
        "check",
        BooleanLogic.all(
            [
                Operator.is_not_contained_by(
                    "ACTARMCD", ["SCRNFAIL", "NOTASSGN", "NOTTRT", "UNPLAN"]
                ),
                Operator.is_not_contained_by("ACTARMCD", set_id="$armcd_list"),
            ]
        ),
    )
    kwargs.setdefault("message", "matched")
    kwargs.setdefault("sensitivity", "record")
    kwargs.setdefault(
        "operations",
        [ops.distinct("$armcd_list", name="ARMCD", domain="TA")],
    )
    kwargs.setdefault(
        "scope",
        Scope(classes_include=["SPECIAL PURPOSE"], domains_include=["DM"]),
    )
    return Rule.record_data(**kwargs)


def _set_submission() -> list:
    dm = table_with_attributes(
        pa.table(
            {
                "ACTARMCD": pa.array(["A", "SCRNFAIL", "B"]),
                "ACTARM": pa.array(["Arm A", "Screen", "Arm B"]),
            }
        ),
        domain="DM",
        dataset_class="SPECIAL PURPOSE",
    )
    ta = table_with_attributes(
        pa.table({"ARMCD": pa.array(["A", "A", None])}),
        domain="TA",
        dataset_class="TRIAL DESIGN",
    )
    return [dm, ta]


def _grouped_count_table() -> pa.Table:
    return table_with_attributes(
        pa.table(
            {
                "TSGRPID": pa.array(["A", "A", "B"]),
                "TSPARMCD": pa.array(["ADDON", "CURTRT", "ADDON"]),
            }
        ),
        domain="TS",
        dataset_class="TRIAL DESIGN",
    )


class RuleOperations(unittest.TestCase):
    def test_record_count_evaluation(self):
        table = table_with_attributes(
            pa.table({"TSPARMCD": pa.array(["TRT"])}),
            domain="TS",
            dataset_class="TRIAL DESIGN",
        )
        rule = _count_rule(output_variables=["$trt_count", "$randqt_count"])
        result = rule.evaluate([table])
        (report,) = result.reports
        self.assertEqual(report.status, "succeeded")
        self.assertEqual(report.outcome, "fail")
        self.assertEqual(result.sensitivity, "dataset")
        values = report.findings[0].values
        self.assertEqual(values["$trt_count"]["value"], 1)
        self.assertEqual(values["$randqt_count"]["value"], 0)

    def test_count_rule_preserves_rows_without_columns(self):
        table = (
            pa.table({"X": [1, 2]})
            .replace_schema_metadata({b"ignored": b"\xff"})
            .select([])
        )
        rule = _count_rule(
            check=BooleanLogic.all(
                [Operator.equal_to("$n", value=pa.scalar(0))]
            ),
            operations=[ops.record_count("$n")],
        )
        yaml = yaml_rule(
            "  all:\n    - {name: $n, operator: equal_to, value: 0}\n",
            sensitivity="Dataset",
            body="Operations:\n  - {id: $n, operator: record_count}\n",
        )
        for result in (
            rule.evaluate([table]),
            evaluate_rule(yaml, [table]),
        ):
            self.assertEqual(result.status, "accepted")
            (report,) = result.reports
            self.assertEqual(report.status, "succeeded")
            self.assertEqual(report.outcome, "pass")
            self.assertEqual(report.findings, ())

    def test_count_comparison_rejects_untyped_null(self):
        table = pa.table({"X": [1]})
        rule = _count_rule(
            check=BooleanLogic.all(
                [Operator.equal_to("$n", value=pa.scalar(None))]
            ),
            operations=[ops.record_count("$n")],
        )
        built = rule.evaluate([table])
        self.assertEqual(built.status, "error")
        self.assertEqual(built.diagnostic.code, "invalid_definition")
        self.assertEqual(built.diagnostic.path, "Check.all[0].value")
        self.assertIsNone(built.diagnostic.line)
        self.assertIsNone(built.diagnostic.column)
        yaml = yaml_rule(
            "  all:\n    - {name: $n, operator: equal_to, value: null}\n",
            sensitivity="Dataset",
            body="Operations:\n  - {id: $n, operator: record_count}\n",
        )
        result = evaluate_rule(yaml, [table])
        self.assertEqual(result.status, "error")
        self.assertEqual(result.diagnostic.code, "invalid_definition")
        self.assertEqual(result.diagnostic.path, "Check.all[0].value")
        self.assertIsNotNone(result.diagnostic.line)

    def test_distinct_set_evaluation(self):
        rule = _set_rule(output_variables=["ACTARMCD", "ACTARM"])
        result = rule.evaluate(_set_submission())
        report, excluded = result.reports
        self.assertEqual(report.outcome, "fail")
        self.assertEqual(excluded.outcome, "skip")
        (finding,) = report.findings
        self.assertEqual(finding.row_number, 3)
        self.assertEqual(finding.values["ACTARMCD"], "B")
        self.assertEqual(finding.values["ACTARM"], "Arm B")

    def test_affix_set_id_membership(self):
        # A same-table `distinct` set drives the affix leaf: the
        # Unicode folded copy holds the lowercase of U+00C4, so `ÄX`
        # folds and passes its one-character prefix while `BX` fails
        # — and null fails.
        table = table_with_attributes(
            pa.table(
                {
                    "VAL": pa.array(["ÄX", "BX", None]),
                    "SRC": pa.array(["Ä", "Ä", "Ä"]),
                }
            ),
            domain="DM",
            dataset_class="SPECIAL PURPOSE",
        )
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.prefix_is_not_contained_by_case_insensitive(
                        "VAL", 1, set_id="$doms"
                    )
                ]
            ),
            message="matched",
            sensitivity="record",
            output_variables=["VAL"],
            operations=[ops.distinct("$doms", name="SRC")],
        )
        result = rule.evaluate([table])
        (report,) = result.reports
        self.assertEqual(report.outcome, "fail")
        self.assertEqual(
            [finding.row_number for finding in report.findings], [2, 3]
        )

    def test_positive_affix_set_id_membership(self):
        # The positive complement over the same `distinct` set: `ÄX`
        # folds and its one-character prefix is in the set, so it
        # fails; `BX` and null pass.
        table = table_with_attributes(
            pa.table(
                {
                    "VAL": pa.array(["ÄX", "BX", None]),
                    "SRC": pa.array(["Ä", "Ä", "Ä"]),
                }
            ),
            domain="DM",
            dataset_class="SPECIAL PURPOSE",
        )
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.prefix_is_contained_by_case_insensitive(
                        "VAL", 1, set_id="$doms"
                    )
                ]
            ),
            message="matched",
            sensitivity="record",
            output_variables=["VAL"],
            operations=[ops.distinct("$doms", name="SRC")],
        )
        result = rule.evaluate([table])
        (report,) = result.reports
        self.assertEqual(report.outcome, "fail")
        self.assertEqual(
            [finding.row_number for finding in report.findings], [1]
        )

    def test_case_insensitive_contains_operation_list(self):
        # A `distinct` `$id` set feeds the case-folding containment:
        # `sys` case-matches the set member `SYS` and fails the
        # positive leaf; `ZZ` and null pass.
        table = table_with_attributes(
            pa.table(
                {
                    "VAL": pa.array(["sys", "ZZ", None]),
                    "SRC": pa.array(["SYS", "SYS", "SYS"]),
                }
            ),
            domain="DM",
            dataset_class="SPECIAL PURPOSE",
        )
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.contains_case_insensitive_operation_list(
                        "$codes", value="VAL"
                    )
                ]
            ),
            message="matched",
            sensitivity="record",
            output_variables=["VAL"],
            operations=[ops.distinct("$codes", name="SRC")],
        )
        result = rule.evaluate([table])
        (report,) = result.reports
        self.assertEqual(report.outcome, "fail")
        self.assertEqual(
            [finding.row_number for finding in report.findings], [1]
        )

    def test_grouped_record_count_evaluation(self):
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.greater_than("$dup", value=pa.scalar(1))]
            ),
            message="matched",
            sensitivity="record",
            output_variables=["$dup", "TSGRPID"],
            operations=[
                ops.record_count("$dup", group="TSGRPID")
            ],
        )
        result = rule.evaluate([_grouped_count_table()])
        (report,) = result.reports
        self.assertEqual(report.outcome, "fail")
        self.assertEqual([f.row_number for f in report.findings], [1, 2])
        self.assertEqual(report.findings[0].values["$dup"], 2)
        self.assertEqual(report.findings[0].values["TSGRPID"], "A")

    def test_operations_argument_shapes(self):
        with self.assertRaises(TypeError):
            ops.record_count(5)
        with self.assertRaises(TypeError):
            ops.record_count("$x", name=5)
        with self.assertRaises(TypeError):
            ops.record_count("$x", filter=["A"])
        with self.assertRaises(TypeError):
            ops.record_count("$x", domain=5)
        with self.assertRaises(TypeError):
            ops.distinct("$x")
        with self.assertRaises(TypeError):
            ops.distinct("$x", name=5)
        with self.assertRaises(TypeError):
            ops.record_count("$x", group=[5])
        with self.assertRaises(TypeError):
            ops.record_count("$grouped", group=[ops.distinct("$x", name="A")])
        with self.assertRaises(TypeError):
            ops.record_count("$x", "A")
        with self.assertRaises(TypeError):
            _count_rule(operations="x")
        with self.assertRaises(TypeError):
            _count_rule(operations=[Operator.exists("A")])
        operation = ops.record_count(id="$x", group=None)
        self.assertEqual(operation.id, "$x")
        with self.assertRaises(AttributeError):
            operation.id = "$different"
        _flag_rule(operations=[operation])

    def test_undefined_operation_reference_matches_string_diagnostic(self):
        op = ops.distinct("$armcd_list", name="ARMCD", domain="TA")
        results = []
        for ref in (op.id, op):
            with self.subTest(ref=ref):
                result = _set_rule(
                    check=BooleanLogic.all(
                        [
                            Operator.is_not_contained_by(
                                "ACTARMCD", set_id=ref
                            )
                        ]
                    ),
                    operations=[],
                ).evaluate(_set_submission())
                self.assertEqual(result.status, "error")
                self.assertEqual(result.diagnostic.code, "invalid_definition")
                self.assertEqual(result.diagnostic.path, "Check.all[0].value")
                self.assertEqual(
                    result.diagnostic.message,
                    'undefined operation id "$armcd_list"',
                )
                results.append(result.to_dict())
        self.assertEqual(len(results), 2)
        self.assertEqual(results[0], results[1])

        table = table_with_attributes(
            pa.table({"TSPARMCD": pa.array(["TRT"])}),
            domain="TS",
            dataset_class="TRIAL DESIGN",
        )
        results = []
        for ref in (op.id, op):
            with self.subTest(ref=ref, output=True):
                result = _count_rule(output_variables=[ref]).evaluate([table])
                self.assertEqual(result.status, "error")
                self.assertEqual(result.diagnostic.code, "invalid_definition")
                self.assertEqual(
                    result.diagnostic.path, "Outcome.Output Variables[0]"
                )
                self.assertEqual(
                    result.diagnostic.message,
                    'undefined operation id "$armcd_list"',
                )
                results.append(result.to_dict())
        self.assertEqual(len(results), 2)
        self.assertEqual(results[0], results[1])

        with self.assertRaises(TypeError):
            Operator.is_contained_by("A", [op])
        with self.assertRaises(ValueError):
            ops.minus("$list", name=[op], subtract=[])

    def test_operation_reference_cannot_be_used_as_a_column_name(self):
        op = ops.record_count("AGE")

        with self.assertRaisesRegex(ValueError, r"must start with '\$'"):
            Operator.greater_than(op, value=pa.scalar(25))
        with self.assertRaisesRegex(ValueError, r"must start with '\$'"):
            ops.max("$maximum", name=op)
        with self.assertRaisesRegex(ValueError, r"must start with '\$'"):
            _flag_rule(output_variables=[op])
        with self.assertRaisesRegex(ValueError, r"must start with '\$'"):
            DomainCondition.operation_equals(op, True)

    def test_set_id_membership_argument_shapes(self):
        with self.assertRaises(ValueError):
            Operator.is_contained_by("A")
        with self.assertRaises(ValueError):
            Operator.is_contained_by("A", ["x"], set_id="$s")
        with self.assertRaises(TypeError):
            Operator.is_contained_by("A", set_id=5)
        with self.assertRaises(ValueError):
            Operator.is_not_contained_by_case_insensitive("A", set_id=None)
        with self.assertRaises(TypeError):
            Operator.is_contained_by("A", None)
        with self.assertRaises(TypeError):
            Operator.is_contained_by("A", values=None)
        with self.assertRaises(TypeError):
            Operator.is_contained_by("A", None, set_id="$s")
        with self.assertRaises(TypeError):
            Operator.is_contained_by("A", 5, set_id="$s")
        self.assertIsInstance(
            Operator.is_contained_by("A", ["x"]),
            type(Operator.exists("A")),
        )
        self.assertIsInstance(
            Operator.is_contained_by("A", values=["x"]),
            type(Operator.exists("A")),
        )
        leaf = Operator.is_not_contained_by("A", set_id="$s")
        with self.assertRaises(ValueError):
            leaf.collect(pa.table({"A": pa.array(["x"])}))

    def test_operation_definition_errors_report_not_raise(self):
        undefined = _set_rule(operations=[])
        self.assertEqual(undefined.evaluate(_set_submission()).status, "error")
        wrong_kind = _set_rule(
            operations=[ops.record_count("$armcd_list")]
        )
        self.assertEqual(wrong_kind.evaluate(_set_submission()).status, "error")
        bad_id = _flag_rule(
            operations=[ops.record_count("no_dollar")]
        )
        self.assertEqual(bad_id.evaluate([_flag_table()]).status, "error")
        set_on_dataset = _set_rule(sensitivity="dataset")
        result = set_on_dataset.evaluate(_set_submission())
        self.assertEqual(result.status, "accepted")
        (finding,) = result.reports[0].findings
        self.assertEqual(finding.failing_row_numbers, (3,))

    def test_scalar_count_grouped_count_and_set_bind_in_same_check(self):
        total = ops.record_count("$total")
        grouped = ops.record_count("$dup", group="TSGRPID")
        selected = ops.distinct("$list", name="TSPARMCD", filter={"TSGRPID": "B"})
        result = Rule.record_data(
            check=BooleanLogic.all([
                Operator.equal_to(total, value=pa.scalar(3)),
                Operator.greater_than(grouped, value=pa.scalar(1)),
                Operator.is_contained_by("TSPARMCD", set_id=selected),
            ]),
            message="matched",
            sensitivity="record",
            output_variables=["TSGRPID", "TSPARMCD", total, grouped, selected],
            operations=[total, grouped, selected],
        ).evaluate([_grouped_count_table()])
        self.assertEqual(result.status, "accepted")
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(finding.row_number, 1)
        self.assertEqual(
            finding.values,
            {
                "TSGRPID": "A",
                "TSPARMCD": "ADDON",
                "$total": 3,
                "$dup": 2,
                "$list": ["ADDON"],
            },
        )

    def test_numeric_distinct_operation_preserves_width_and_reports_exact_members(self):
        sv = table_with_attributes(
            pa.table({"VISITNUM": pa.array([1.01], type=pa.float32())}),
            domain="SV",
            dataset_class="TRIAL DESIGN",
        )
        same = table_with_attributes(
            pa.table({"VISITNUM": pa.array([1.01, 1.02], type=pa.float32())}),
            domain="DM",
            dataset_class="SPECIAL PURPOSE",
        )
        selected = ops.distinct("$visits", name="VISITNUM", domain="SV")
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.is_not_contained_by("VISITNUM", set_id=selected)]
            ),
            message="visit",
            sensitivity="record",
            output_variables=["VISITNUM", selected],
            operations=[selected],
            scope=Scope(classes_include=["SPECIAL PURPOSE"], domains_include=["DM"]),
        )
        report = rule.evaluate([same, sv]).reports[0]
        self.assertEqual(report.outcome, "fail")
        self.assertEqual([finding.row_number for finding in report.findings], [2])
        self.assertEqual(report.findings[0].values["VISITNUM"], float(pa.scalar(1.02, type=pa.float32()).as_py()))
        self.assertEqual(
            report.findings[0].values["$visits"],
            [float(pa.scalar(1.01, type=pa.float32()).as_py())],
        )

        wider = table_with_attributes(
            pa.table({"VISITNUM": pa.array([1.01], type=pa.float64())}),
            domain="DM",
            dataset_class="SPECIAL PURPOSE",
        )
        report = rule.evaluate([wider, sv]).reports[0]
        self.assertEqual(report.outcome, "fail")
        self.assertEqual([finding.row_number for finding in report.findings], [1])

    def test_decimal_distinct_operation_reports_exact_decimal_members(self):
        sv = table_with_attributes(
            pa.table(
                {"VISITNUM": pa.array([Decimal("1.01")], type=pa.decimal128(4, 2))}
            ),
            domain="SV",
            dataset_class="TRIAL DESIGN",
        )
        dm = table_with_attributes(
            pa.table(
                {
                    "VISITNUM": pa.array(
                        [Decimal("1.010"), Decimal("2")], type=pa.decimal128(4, 3)
                    )
                }
            ),
            domain="DM",
            dataset_class="SPECIAL PURPOSE",
        )
        selected = ops.distinct("$visits", name="VISITNUM", domain="SV")
        report = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.is_not_contained_by("VISITNUM", set_id=selected)]
            ),
            message="visit",
            sensitivity="record",
            output_variables=["VISITNUM", selected],
            operations=[selected],
            scope=Scope(classes_include=["SPECIAL PURPOSE"], domains_include=["DM"]),
        ).evaluate([dm, sv]).reports[0]
        self.assertEqual(report.outcome, "fail")
        self.assertEqual([finding.row_number for finding in report.findings], [2])
        self.assertEqual(report.findings[0].values["VISITNUM"], Decimal("2.000"))
        self.assertEqual(report.findings[0].values["$visits"], [Decimal("1.01")])

        float_target = table_with_attributes(
            pa.table({"VISITNUM": pa.array([1.01], type=pa.float64())}),
            domain="DM",
            dataset_class="SPECIAL PURPOSE",
        )
        result = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.is_not_contained_by("VISITNUM", set_id=selected)]
            ),
            message="visit",
            sensitivity="record",
            operations=[selected],
            scope=Scope(classes_include=["SPECIAL PURPOSE"], domains_include=["DM"]),
        ).evaluate([float_target, sv])
        report = result.reports[0]
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "evaluation_error")
        self.assertIn("unsupported type Float64", report.diagnostic.message)

    def test_grouped_count_used_only_as_output(self):
        result = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.greater_than("$dup", value=pa.scalar(1))]
            ),
            message="matched",
            sensitivity="record",
            output_variables=["TSGRPID", "$other"],
            operations=[
                ops.record_count("$dup", group="TSGRPID"),
                ops.record_count(
                    "$other", group="TSGRPID", filter={"TSPARMCD": "ADDON"}
                ),
            ],
        ).evaluate([_grouped_count_table()])
        self.assertEqual(result.status, "accepted")
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual(
            [(f.row_number, f.values) for f in report.findings],
            [
                (1, {"TSGRPID": "A", "$other": 1}),
                (2, {"TSGRPID": "A", "$other": 1}),
            ],
        )

    def test_contains_operation_refs_match_yaml_parity(self):
        table = table_with_attributes(
            pa.table(
                {
                    "USUBJID": pa.array(["s1", "s2"]),
                    "CELL": pa.array(["ABC", "XXX"]),
                    "NEEDLE": pa.array(["BC", "BC"]),
                }
            ),
            domain="DS",
            dataset_class="FINDINGS",
        )
        mapped = ops.map(
            "$mapped",
            map=[
                {"USUBJID": "s1", "output": "BC"},
                {"USUBJID": "s2", "output": "BC"},
            ],
        )

        def evaluate(check, operations):
            return Rule.record_data(
                check=BooleanLogic.all([check]),
                message="contains",
                sensitivity="record",
                operations=operations,
            ).evaluate([table]).reports[0]

        for column in ("$mapped", mapped):
            with self.subTest(column=column):
                report = evaluate(
                    Operator.contains("CELL", column=column), [mapped]
                )
                self.assertEqual(report.status, "succeeded")
                self.assertEqual([f.row_number for f in report.findings], [1])

        report = evaluate(Operator.does_not_contain("CELL", column="$mapped"), [mapped])
        self.assertEqual(report.status, "succeeded")
        self.assertEqual([f.row_number for f in report.findings], [2])

        report = evaluate(Operator.contains(mapped, value="BC"), [mapped])
        self.assertEqual(report.status, "succeeded")
        self.assertEqual([f.row_number for f in report.findings], [1, 2])

    def test_contains_operation_ref_on_both_sides_and_scalar_rhs(self):
        table = table_with_attributes(
            pa.table(
                {
                    "USUBJID": pa.array(["s1", "s2"]),
                    "CELL": pa.array(["ABC", "XXX"]),
                    "NEEDLE": pa.array(["BC", "BC"]),
                }
            ),
            domain="DS",
            dataset_class="FINDINGS",
        )
        mapped1 = ops.map(
            "$mapped1",
            map=[
                {"USUBJID": "s1", "output": "ABC"},
                {"USUBJID": "s2", "output": "XX"},
            ],
        )
        mapped2 = ops.map(
            "$mapped2",
            map=[
                {"USUBJID": "s1", "output": "BC"},
                {"USUBJID": "s2", "output": "BC"},
            ],
        )
        rule = Rule.record_data(
            check=BooleanLogic.all([Operator.contains(mapped1, column=mapped2)]),
            message="contains",
            sensitivity="record",
            operations=[mapped1, mapped2],
        )
        report = rule.evaluate([table]).reports[0]
        self.assertEqual(report.status, "succeeded")
        self.assertEqual([f.row_number for f in report.findings], [1])

        scalar_max = ops.max("$scalar_max", name="NEEDLE")
        rule = Rule.record_data(
            check=BooleanLogic.all([Operator.contains("CELL", column="$scalar_max")]),
            message="contains",
            sensitivity="record",
            operations=[scalar_max],
        )
        report = rule.evaluate([table]).reports[0]
        self.assertEqual(report.status, "succeeded")
        self.assertEqual([f.row_number for f in report.findings], [1])

    def test_string_operation_refs_validate_operand_signatures(self):
        table = table_with_attributes(
            pa.table({"CELL": pa.array(["ABC"])}),
            domain="DS",
            dataset_class="FINDINGS",
        )
        distinct = ops.distinct("$distinct", name="CELL")
        checks = [
            Operator.prefix_not_equal_to("CELL", 1, column="$distinct"),
            Operator.suffix_equal_to("CELL", 1, column="$distinct"),
        ]
        for check in checks:
            with self.subTest(check=check):
                result = Rule.record_data(
                    check=BooleanLogic.all([check]),
                    message="invalid",
                    sensitivity="record",
                    operations=[distinct],
                ).evaluate([table])
                self.assertEqual(result.status, "error")
                self.assertEqual(result.diagnostic.code, "invalid_definition")
                self.assertEqual(result.diagnostic.path, "Check.all[0].value")



if __name__ == "__main__":
    unittest.main()

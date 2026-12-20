"""Public ``Operations`` schema-result acceptance tests: the
standalone ``variable_exists``, ``variable_count``,
``study_domains``, and ``get_column_order_from_dataset`` reads, plus
the two adopted rule shapes — a ``variable_exists`` Boolean inside a
Domain Presence Check (the CORE-900001 shape) and a
``variable_count`` integer bound into a Dataset-sensitivity Record
Data check (the CORE-900002 shape)."""

import unittest

import pyarrow as pa

from core_rs import (
    BooleanLogic,
    DomainCondition,
    Operations,
    Operator,
    Rule,
    Scope,
    evaluate_rule,
)
from core_rs import operations as ops

from case_runner import table_with_attributes


def empty_table(columns, **attributes):
    """A typed zero-row table carrying schema attributes."""
    return table_with_attributes(
        pa.table({name: pa.array([], type=dtype) for name, dtype in columns}),
        **attributes,
    )


DOMAIN_PRESENCE_RULE = """Core:
  Id: CORE-900001
  Version: "1"
  Status: Draft
Description: MIDS present but TM absent
Executability: Fully Executable
Authorities:
- Organization: CDISC
Rule Type: Domain Presence Check
Sensitivity: Dataset
Scope:
  Classes:
    Include: [ALL]
  Domains:
    Include: [ALL]
Outcome:
  Message: MIDS is present but TM is not
  Output Variables: [$MIDS_VARIABLE_PRESENT, TM]
Operations:
- id: $MIDS_VARIABLE_PRESENT
  operator: variable_exists
  name: MIDS
Check:
  all:
    - name: $MIDS_VARIABLE_PRESENT
      operator: equal_to
      value: true
    - name: TM
      operator: not_exists
"""

VARIABLE_COUNT_RULE = """Core:
  Id: CORE-900002
  Version: "1"
  Status: Draft
Description: --LNKID present in one domain but not another
Executability: Fully Executable
Authorities:
- Organization: CDISC
Rule Type: Record Data
Sensitivity: Dataset
Scope:
  Classes:
    Include: [ALL]
  Domains:
    Include: [FA]
Outcome:
  Message: --LNKID is present in one domain but not present in another domain
  Output Variables: [--LNKID, $LNKID_variable_count]
Operations:
- id: $LNKID_variable_count
  operator: variable_count
  name: --LNKID
Check:
  all:
    - name: --LNKID
      operator: exists
    - name: $LNKID_variable_count
      operator: less_than
      value: 2
"""


class StandaloneOperationsTest(unittest.TestCase):
    def test_variable_exists(self):
        ae = empty_table(
            [("AETERM", pa.string()), ("MIDS", pa.string())], domain="AE"
        )
        self.assertIs(Operations.variable_exists(ae, name="MIDS"), True)
        self.assertIs(Operations.variable_exists(ae, name="--TERM"), True)
        self.assertIs(Operations.variable_exists(ae, name="mids"), False)
        self.assertIs(Operations.variable_exists(ae, name="--MIDS"), False)
        with self.assertRaises(ValueError):
            Operations.variable_exists(
                ae.replace_schema_metadata(None), name="--TERM"
            )

    def test_variable_count(self):
        ae = empty_table(
            [("AEXLNKID", pa.string())], name="aex", domain="AE"
        )
        fa = empty_table([("FALNKID", pa.string())], name="FA", domain="FA")
        dm = empty_table([("STUDYID", pa.string())], name="DM", domain="DM")
        self.assertEqual(
            Operations.variable_count([ae, fa, dm], name="--LNKID"), 2
        )
        self.assertEqual(
            Operations.variable_count(
                [ae, fa, dm], name="faLNKID", target_domain="FA"
            ),
            2,
        )
        self.assertEqual(
            Operations.variable_count([ae, fa, dm], name="STUDYID"), 1
        )
        with self.assertRaises(ValueError):
            Operations.variable_count(
                [ae.replace_schema_metadata(None)], name="--LNKID"
            )

    def test_study_domains(self):
        ae = empty_table([("A", pa.string())], name="aex", domain="AE")
        fa = empty_table([("B", pa.string())], name="FA", domain="FA")
        ae2 = empty_table([("C", pa.string())], name="ae2", domain="AE")
        self.assertEqual(
            Operations.study_domains([ae, fa, ae2]), ["AE", "FA"]
        )
        with self.assertRaises(ValueError):
            Operations.study_domains([ae, ae.replace_schema_metadata(None)])

    def test_get_column_order_from_dataset(self):
        ae = empty_table(
            [("studyid", pa.string()), ("faLNKID", pa.string())], domain="AE"
        )
        self.assertEqual(
            Operations.get_column_order_from_dataset(ae),
            ["STUDYID", "FALNKID"],
        )


class DomainPresenceVariableExistsTest(unittest.TestCase):
    """The CORE-900001 shape, built and YAML."""

    def built(self, *, domain=None, use_ref=False):
        operation = ops.variable_exists(
            "$MIDS_VARIABLE_PRESENT", name="MIDS", domain=domain
        )
        reference = operation if use_ref else operation.id
        return Rule.domain_presence(
            check=DomainCondition.all(
                [
                    DomainCondition.operation_equals(reference, True),
                    DomainCondition.not_exists("TM"),
                ]
            ),
            message="MIDS is present but TM is not",
            output_variables=[reference, "TM"],
            operations=[operation],
        )

    def test_mids_present_fails(self):
        ae = empty_table(
            [("MIDS", pa.string()), ("AETERM", pa.string())],
            domain="AE",
            dataset_class="FINDINGS",
            file_name="ae.xpt",
        )
        for rule in (
            DOMAIN_PRESENCE_RULE,
            self.built(),
            self.built(use_ref=True),
        ):
            (report,) = (
                evaluate_rule(rule, [ae])
                if isinstance(rule, str)
                else rule.evaluate([ae])
            ).reports
            self.assertEqual(
                (report.status, report.outcome), ("succeeded", "fail")
            )
            (finding,) = report.findings
            self.assertEqual(
                finding.values["$MIDS_VARIABLE_PRESENT"]["value"], True
            )
            self.assertIsNone(finding.values["TM"]["value"])

    def test_explicit_domain_selects_source_schema(self):
        ae = empty_table(
            [("AETERM", pa.string())], domain="AE", dataset_class="FINDINGS"
        )
        dm = empty_table(
            [("MIDS", pa.string())], domain="DM", dataset_class="FINDINGS"
        )
        self.assertEqual(
            self.built().evaluate([ae, dm]).reports[0].outcome, "pass"
        )
        self.assertEqual(
            self.built(domain="DM").evaluate([ae, dm]).reports[0].outcome,
            "fail",
        )

    def test_mids_absent_passes(self):
        ae = empty_table(
            [("AETERM", pa.string())], domain="AE", dataset_class="FINDINGS"
        )
        for rule in (DOMAIN_PRESENCE_RULE, self.built()):
            (report,) = (
                evaluate_rule(rule, [ae])
                if isinstance(rule, str)
                else rule.evaluate([ae])
            ).reports
            self.assertEqual(
                (report.status, report.outcome), ("succeeded", "pass")
            )


class VariableCountTest(unittest.TestCase):
    """The CORE-900002 shape, built and YAML."""

    def built(self):
        return Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.exists("--LNKID"),
                    Operator.less_than(
                        "$LNKID_variable_count", value=pa.scalar(2)
                    ),
                ]
            ),
            message="--LNKID is present in one domain but not present in another domain",
            sensitivity="dataset",
            output_variables=["--LNKID", "$LNKID_variable_count"],
            scope=Scope(domains_include=["FA"]),
            operations=[
                ops.variable_count(
                    "$LNKID_variable_count", name="--LNKID"
                )
            ],
        )

    def submission(self, ae_columns):
        fa = pa.table(
            {
                "FALNKID": pa.array(["link-value"], type=pa.string()),
                "FASEQ": pa.array([1], type=pa.int64()),
            }
        )
        fa = table_with_attributes(
            fa, name="FA", domain="FA", dataset_class="FINDINGS"
        )
        ae = empty_table(ae_columns, name="AEX", domain="AE", dataset_class="FINDINGS")
        return [fa, ae]

    def test_two_datasets_passes(self):
        # The variable is declared on both schemas — the count is 2
        # even though AE sits outside the FA-only Scope.
        for rule in (VARIABLE_COUNT_RULE, self.built()):
            inputs = self.submission([("AEXLNKID", pa.string())])
            reports = (
                evaluate_rule(rule, inputs)
                if isinstance(rule, str)
                else rule.evaluate(inputs)
            ).reports
            self.assertEqual(
                (reports[0].status, reports[0].outcome), ("succeeded", "pass")
            )

    def test_one_dataset_fails(self):
        for rule in (VARIABLE_COUNT_RULE, self.built()):
            inputs = self.submission([("AEXOTHER", pa.string())])
            reports = (
                evaluate_rule(rule, inputs)
                if isinstance(rule, str)
                else rule.evaluate(inputs)
            ).reports
            self.assertEqual(
                (reports[0].status, reports[0].outcome), ("succeeded", "fail")
            )
            (finding,) = reports[0].findings
            # `--LNKID` projects under the expanded column name.
            self.assertEqual(finding.values["FALNKID"]["value"], "link-value")
            self.assertEqual(finding.values["$LNKID_variable_count"]["value"], 1)


if __name__ == "__main__":
    unittest.main()

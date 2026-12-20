"""Public smoke tests for ``Operations.referenced_domain_variable_names``
— the schema-only read returning the first matching domain's
declared variable names, uppercased and deduplicated without the
internal columns — plus the CORE-900001 ``Child`` rule binding."""

import unittest

import pyarrow as pa

from core_rs import Operations, evaluate_rule

from case_runner import submission

RULE_YAML = """\
Core: {Id: CORE-900001, Version: "1", Status: Draft}
Description: rdnv smoke
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Check:
  all:
    - name: RDOMAIN
      operator: exists
    - name: IDVAR
      operator: non_empty
    - name: IDVAR
      operator: is_not_contained_by
      value: $rdomain_variables
Match Datasets:
  - Child: true
    Keys: [USUBJID]
    Name: CO
Operations:
  - domain: CO
    id: $rdomain_variables
    name: RDOMAIN
    operator: referenced_domain_variable_names
Outcome:
  Message: bad variable
  Output Variables: [IDVAR, RDOMAIN]
Rule Type: Record Data
Scope:
  Classes: {Include: [SPECIAL PURPOSE]}
  Domains: {Include: [CO]}
Sensitivity: Record
"""

CO = {"dataset_id": "co-id", "name": "CO", "domain": "CO",
      "dataset_class": "SPECIAL PURPOSE"}
AE = {"dataset_id": "ae-id", "name": "AE", "domain": "AE",
      "dataset_class": "EVENTS"}


def co_table():
    return pa.table(
        {
            "USUBJID": pa.array(["U1", "U1"], type=pa.string()),
            "RDOMAIN": pa.array(["AE", "AE"], type=pa.string()),
            "IDVAR": pa.array(["AESEQ", "NOPE"], type=pa.string()),
        }
    )


def ae_table():
    table = pa.table(
        {
            "AESEQ": pa.array([], type=pa.int64()),
            "id": pa.array([], type=pa.string()),
            "AETERM": pa.array([], type=pa.string()),
        }
    )
    # The `domain` selector is the dataset's schema attribute, like
    # the loader attaches — schema metadata, not a column.
    return table.replace_schema_metadata({b"domain": b"AE"})


class ReferencedDomainVariableNames(unittest.TestCase):
    def test_direct_names(self):
        names = Operations.referenced_domain_variable_names(
            [ae_table()], domain="ae"
        )
        self.assertEqual(names, ["AESEQ", "AETERM"])
        # No match / no domain — empty.
        self.assertEqual(
            Operations.referenced_domain_variable_names(
                [ae_table()], domain="ZZ"
            ),
            [],
        )
        self.assertEqual(
            Operations.referenced_domain_variable_names(
                [ae_table()], domain=None
            ),
            [],
        )

    def test_yaml_child_membership(self):
        co, ae = evaluate_rule(
            RULE_YAML,
            submission({"co-id": co_table(), "ae-id": ae_table()}, CO, AE),
        ).reports
        self.assertEqual((co.status, co.outcome), ("succeeded", "fail"))
        findings = co.findings
        self.assertEqual(len(findings), 1)
        self.assertEqual(findings[0].values["IDVAR"], "NOPE")
        self.assertEqual(findings[0].values["RDOMAIN"], "AE")

    def test_yaml_child_list_output(self):
        yaml = RULE_YAML.replace(
            "Output Variables: [IDVAR, RDOMAIN]",
            "Output Variables: [IDVAR, RDOMAIN, $rdomain_variables]",
        )
        co, ae = evaluate_rule(
            yaml,
            submission({"co-id": co_table(), "ae-id": ae_table()}, CO, AE),
        ).reports
        self.assertEqual((co.status, co.outcome), ("succeeded", "fail"))
        findings = co.findings
        self.assertEqual(len(findings), 1)
        # The failing row's RDOMAIN=AE selects that schema's
        # declared names — internals dropped — as a Python list.
        self.assertEqual(
            findings[0].values["$rdomain_variables"], ["AESEQ", "AETERM"]
        )


if __name__ == "__main__":
    unittest.main()

"""Structured rule metadata and dual digests on evaluation results."""

import hashlib
import unittest

import pyarrow as pa

from core_rs import BooleanLogic, Operator, Rule, RuleMetadata, evaluate_rule

CDISC_YAML = """Core: {Id: TESTRULE01, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
    Standards:
      - Name: SDTMIG
        Version: "3-4"
        References:
          - Rule Identifier:
              Id: CG0001
              Version: "1"
  - Organization: FDA
    Standards:
      - Name: SDTMIG
        Version: "3-4"
        References:
          - Rule Identifier:
              Id: FD0001
              Version: "2"
  - Organization: PMDA
    Standards:
      - Name: SDTMIG
        Version: "3-4"
Rule Type: Record Data
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Sensitivity: Record
Outcome: {Message: value mismatch}
Check:
  all:
    - name: A
      operator: equal_to
      value: '1'
      value_is_literal: true
"""

CUSTOM_YAML = """Check:
  all:
    - {name: A, operator: equal_to, value: '1', value_is_literal: true}
Outcome: {Message: custom failed}
"""


def table():
    return pa.table({"A": ["1", "2"]})


def evaluate(yaml_text, **kwargs):
    return evaluate_rule(yaml_text, [table()], **kwargs)


class RuleMetadataTests(unittest.TestCase):
    def test_cdisc_yaml_populates_all_fields(self):
        result = evaluate(CDISC_YAML)
        self.assertEqual(result.status, "accepted")
        metadata = result.rule_metadata
        self.assertIsInstance(metadata, RuleMetadata)
        self.assertEqual(metadata.core_version, "1")
        self.assertEqual(metadata.core_status, "Draft")
        self.assertEqual(metadata.executability, "Fully Executable")
        self.assertEqual(len(metadata.authorities), 3)
        cdisc, fda, pmda = metadata.authorities
        self.assertEqual(cdisc.organization, "CDISC")
        self.assertEqual(cdisc.standard, "SDTMIG")
        self.assertEqual(cdisc.standard_version, "3-4")
        self.assertEqual(cdisc.rule_identifier_id, "CG0001")
        self.assertEqual(cdisc.rule_identifier_version, "1")
        self.assertEqual(fda.organization, "FDA")
        self.assertEqual(fda.rule_identifier_id, "FD0001")
        self.assertEqual(pmda.organization, "PMDA")
        self.assertEqual(pmda.standard, "SDTMIG")
        self.assertIsNone(pmda.rule_identifier_id)
        self.assertEqual(metadata.source_sha256, hashlib.sha256(CDISC_YAML.encode()).hexdigest())
        self.assertIsNotNone(metadata.definition_sha256)
        self.assertEqual(len(metadata.definition_sha256), 64)

        as_dict = metadata.to_dict()
        self.assertEqual(as_dict["core_status"], "Draft")
        self.assertEqual(len(as_dict["authorities"]), 3)
        self.assertEqual(as_dict["authorities"][0]["rule_identifier_id"], "CG0001")
        self.assertEqual(as_dict["source_sha256"], metadata.source_sha256)
        # The batch result's to_dict intentionally excludes metadata.
        self.assertNotIn("rule_metadata", result.to_dict())

    def test_definition_digest_invariance_and_sensitivity(self):
        base = evaluate(CDISC_YAML).rule_metadata

        commented = "# a comment\n" + CDISC_YAML.replace("a test rule", "another description")
        edited = evaluate(commented).rule_metadata
        self.assertEqual(edited.definition_sha256, base.definition_sha256)
        self.assertNotEqual(edited.source_sha256, base.source_sha256)

        reordered = (
            "Check:\n  all:\n    - {name: A, operator: equal_to, value: '1', value_is_literal: true}\n"
            "Outcome: {Message: value mismatch}\n"
            "Sensitivity: Record\n"
            "Scope:\n  Domains: {Include: [ALL]}\n  Classes: {Include: [ALL]}\n"
            "Rule Type: Record Data\n"
            "Authorities:\n  - Organization: CDISC\n    Standards:\n      - Name: SDTMIG\n        Version: \"3-4\"\n        References:\n          - Rule Identifier:\n              Id: CG0001\n              Version: \"1\"\n  - Organization: FDA\n    Standards:\n      - Name: SDTMIG\n        Version: \"3-4\"\n        References:\n          - Rule Identifier:\n              Id: FD0001\n              Version: \"2\"\n  - Organization: PMDA\n    Standards:\n      - Name: SDTMIG\n        Version: \"3-4\"\n"
            "Executability: Fully Executable\n"
            "Description: a test rule\n"
            'Core: {Status: Draft, Version: "1", Id: TESTRULE01}\n'
        )
        self.assertEqual(evaluate(reordered).rule_metadata.definition_sha256, base.definition_sha256)

        for edit in (
            CDISC_YAML.replace("value: '1'", "value: '2'"),
            CDISC_YAML.replace("value mismatch", "other message"),
            CDISC_YAML.replace("Classes: {Include: [ALL]}", "Classes: {Include: [TRIAL DESIGN]}"),
        ):
            changed = evaluate(edit).rule_metadata
            self.assertNotEqual(changed.definition_sha256, base.definition_sha256)
            self.assertNotEqual(changed.source_sha256, base.source_sha256)

    def test_syntax_error_and_rejection_metadata(self):
        broken = "Core: [unclosed\n"
        result = evaluate(broken)
        self.assertEqual(result.status, "error")
        metadata = result.rule_metadata
        self.assertEqual(metadata.source_sha256, hashlib.sha256(broken.encode()).hexdigest())
        self.assertIsNone(metadata.definition_sha256)

        unsupported = evaluate(CDISC_YAML.replace("equal_to", "conformant_value_data_type"))
        self.assertEqual(unsupported.status, "unsupported")
        metadata = unsupported.rule_metadata
        self.assertIsNotNone(metadata.source_sha256)
        self.assertIsNotNone(metadata.definition_sha256)
        self.assertEqual(metadata.core_status, "Draft")
        self.assertEqual(len(metadata.authorities), 3)

    def test_custom_yaml_and_code_built_defaults(self):
        custom = evaluate(CUSTOM_YAML, format="custom")
        self.assertEqual(custom.status, "accepted")
        metadata = custom.rule_metadata
        self.assertIsNotNone(metadata.source_sha256)
        self.assertIsNotNone(metadata.definition_sha256)
        self.assertIsNone(metadata.core_version)
        self.assertEqual(metadata.authorities, ())

        built = Rule.record_data(
            check=BooleanLogic.all([Operator.non_empty("A")]),
            message="custom failed",
            sensitivity="record",
        ).evaluate([table()])
        default = built.rule_metadata
        self.assertEqual(default, RuleMetadata())
        self.assertIsNone(default.source_sha256)
        self.assertIsNone(default.definition_sha256)
        self.assertEqual(
            built.rule_metadata.to_dict(),
            {
                "core_version": None,
                "core_status": None,
                "executability": None,
                "authorities": [],
                "source_sha256": None,
                "definition_sha256": None,
            },
        )


if __name__ == "__main__":
    unittest.main()

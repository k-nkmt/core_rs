"""`Sensitivity: Study` findings through the public Python API —
reduced CORE-900001: a `Domain Presence Check` decided once over the
submission inventory reports a single `StudyFinding` beside an empty
`reports`, with the checked domain's output projected `None` and a
present output domain carrying its `source_input_index`."""

import unittest

import pyarrow as pa

from core_rs import (
    DomainCondition,
    ReferenceData,
    Rule,
    ScopeContext,
    StudyFinding,
    evaluate_rule,
)

from case_runner import table_with_attributes


RULE_YAML = """\
Core: {Id: TESTSTUDY1, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Domain Presence Check
Sensitivity: Study
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Outcome:
  Message: Missing TS dataset.
  Output Variables: [TS]
Check:
  all:
    - name: TS
      operator: not_exists
"""

USE_CASE_YAML = RULE_YAML.replace(
    "  Domains: {Include: [ALL]}\n",
    "  Domains: {Include: [ALL]}\n  Use Case: INDH\n",
).replace("name: TS", "name: DM").replace(
    "Output Variables: [TS]", "Output Variables: [DM]"
)


def entry(domain, file_name=None):
    return table_with_attributes(
        pa.table({"DUMMY": pa.array([], type=pa.string())}),
        domain=domain,
        file_name=file_name,
    )


class StudyFindings(unittest.TestCase):
    def test_missing_domain_reports_one_finding(self):
        result = evaluate_rule(
            RULE_YAML,
            [entry("AE", "ae.xpt"), entry("LB", "lb.xpt")],
        )
        self.assertEqual(result.sensitivity, "study")
        self.assertEqual(result.reports, ())
        study = result.study
        self.assertIsNotNone(study)
        self.assertEqual((study.status, study.outcome), ("succeeded", "fail"))
        self.assertIsNone(study.diagnostic)
        finding = result.study_finding
        self.assertIsInstance(finding, StudyFinding)
        self.assertEqual(finding.message, "Missing TS dataset.")
        self.assertEqual(finding.reason.code, "missing_domain")
        self.assertEqual(finding.reason.domain, "TS")
        self.assertEqual(
            finding.values, {"TS": {"value": None, "source_input_index": None}}
        )

    def test_empty_submission_still_fails(self):
        result = evaluate_rule(RULE_YAML, [])
        self.assertEqual(result.reports, ())
        self.assertEqual(result.study.outcome, "fail")
        self.assertEqual(result.study_finding.reason.domain, "TS")

    def test_present_domain_passes_without_finding(self):
        result = evaluate_rule(RULE_YAML, [entry("TS", "ts.xpt")])
        self.assertEqual(result.reports, ())
        self.assertEqual(result.study.outcome, "pass")
        self.assertIsNone(result.study.finding)
        self.assertIsNone(result.study_finding)

    def test_present_output_domain_provenance(self):
        yaml = RULE_YAML.replace(
            "Output Variables: [TS]", "Output Variables: [TS, DM]"
        )
        result = evaluate_rule(yaml, [entry("DM", "dm.xpt"), entry("AE")])
        finding = result.study_finding
        self.assertEqual(
            finding.values["DM"],
            {"value": "dm.xpt", "source_input_index": 0},
        )
        self.assertEqual(
            finding.values["TS"], {"value": None, "source_input_index": None}
        )

    def test_study_to_dict(self):
        result = evaluate_rule(RULE_YAML, [entry("AE", "ae.xpt")])
        payload = result.to_dict()["study"]
        self.assertEqual(payload["status"], "succeeded")
        self.assertEqual(payload["outcome"], "fail")
        self.assertEqual(
            payload["finding"],
            {
                "message": "Missing TS dataset.",
                "reason": {"code": "missing_domain", "domain": "TS"},
                "values": {"TS": {"value": None, "source_input_index": None}},
            },
        )

    def test_use_case_skip_and_unknown(self):
        # A SEND TIG context excludes the INDH use case.
        result = evaluate_rule(
            USE_CASE_YAML,
            [],
            references=ReferenceData(scope_context=ScopeContext.tig("send")),
        )
        self.assertEqual(result.study.outcome, "skip")
        self.assertIsNone(result.study.finding)
        # A TIG context without a declared substandard is incomplete.
        result = evaluate_rule(
            USE_CASE_YAML,
            [],
            references=ReferenceData(scope_context=ScopeContext.tig()),
        )
        self.assertEqual(result.study.status, "incomplete")
        self.assertEqual(
            result.study.diagnostic.code, "missing_scope_attribute"
        )
        # SDTM applies INDH: missing DM still fails.
        result = evaluate_rule(
            USE_CASE_YAML,
            [],
            references=ReferenceData(scope_context=ScopeContext.tig("sdtm")),
        )
        self.assertEqual(result.study.outcome, "fail")
        self.assertEqual(result.study_finding.reason.domain, "DM")

    def test_code_built_study_rule(self):
        rule = Rule.domain_presence(
            check=DomainCondition.all([DomainCondition.not_exists("TS")]),
            message="Missing TS dataset.",
            sensitivity="study",
            output_variables=["TS"],
        )
        result = rule.evaluate([entry("AE", "ae.xpt")])
        self.assertEqual(result.reports, ())
        self.assertEqual(result.study.outcome, "fail")
        self.assertEqual(result.study_finding.reason.domain, "TS")
        self.assertEqual(
            result.study_finding.values,
            {"TS": {"value": None, "source_input_index": None}},
        )

    def test_single_table_submission_decides_the_study_check(self):
        result = evaluate_rule(RULE_YAML, [entry("TS", "ts.xpt")])
        self.assertEqual(result.reports, ())
        self.assertEqual(result.study.status, "succeeded")
        self.assertEqual(result.study.outcome, "pass")


if __name__ == "__main__":
    unittest.main()

import unittest

import pyarrow as pa

from core_rs import Operations, ReferenceData, evaluate_rule


RULE = """\
Core: {Id: REFERENCE-TABLE, Version: "1", Status: Draft}
Description: Check the version against the selected reference rows
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [TS]}
Operations:
  - id: $versions
    operator: distinct
    domain: submission_standards
    name: property_version
    filter: {standard: SDTM}
  - id: $count
    operator: record_count
    domain: submission_standards
    filter: {standard: SDTM}
Check:
  all:
    - {name: TSVAL, operator: is_not_contained_by, value: $versions}
Outcome:
  Message: Version missing
  Output Variables: [TSVAL, $count]
"""


class ReferenceTableTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.ts = pa.table({"TSVAL": ["3.4", "1.0"]}).replace_schema_metadata(
            {b"name": b"TS", b"domain": b"TS", b"file_name": b"ts.xpt"}
        )
        cls.catalog = pa.table(
            {"standard": ["SDTM", "SEND", "SDTM"], "property_version": ["3.4", "1.0", "3.4"]}
        )

    def test_distinct_and_record_count_read_the_named_table(self):
        self.assertEqual(
            Operations.distinct(
                self.catalog, name="property_version", filter={"standard": "SDTM"}
            ),
            ["3.4"],
        )
        refs = ReferenceData(tables={"submission_standards": self.catalog})
        (report,) = evaluate_rule(RULE, [self.ts], references=refs).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(finding.values, {"TSVAL": "1.0", "$count": 2})

    def test_missing_reference_and_empty_reference_are_distinct(self):
        (missing,) = evaluate_rule(RULE, [self.ts]).reports
        self.assertEqual(missing.status, "incomplete")
        self.assertEqual(missing.diagnostic.code, "missing_reference")
        refs = ReferenceData(tables={"submission_standards": self.catalog.slice(0, 0)})
        (report,) = evaluate_rule(RULE, [self.ts], references=refs).reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        self.assertEqual([finding.values["$count"] for finding in report.findings], [0, 0])

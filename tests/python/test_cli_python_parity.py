"""CLI/Python parity for file reading and Define-XML multi-IG resolution."""

import json
import pathlib
import struct
import subprocess
import tempfile
import unittest

from core_rs import (
    DefineMetadata,
    LibraryMetadata,
    ReferenceData,
    evaluate_rule,
    read_dataset,
)

ROOT = pathlib.Path(__file__).resolve().parents[2]
BINARY = ROOT / "target" / "debug" / "core-rs"


def fixed(text, length):
    data = str(text).encode("utf-8")
    assert len(data) <= length
    return data + b" " * (length - len(data))


def push_record(out, data):
    assert len(data) == 80
    out.extend(data)


def write_xpt(name, columns, rows):
    """Write the small single-member XPT v5 shape used by the parity fixture."""
    out = bytearray()
    push_record(
        out,
        b"HEADER RECORD*******LIBRARY HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    )
    push_record(
        out,
        fixed("SAS", 8)
        + fixed("SAS", 8)
        + fixed("SASLIB", 8)
        + fixed("9.4", 8)
        + fixed("LINUX", 8)
        + fixed("", 24)
        + fixed("01JAN24:00:00:00", 16),
    )
    push_record(out, fixed("01JAN24:00:00:00", 16) + fixed("", 64))
    push_record(
        out,
        b"HEADER RECORD*******MEMBER  HEADER RECORD!!!!!!!000000000000000001600000000140  ",
    )
    push_record(
        out,
        b"HEADER RECORD*******DSCRPTR HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    )
    push_record(
        out,
        fixed("SAS", 8)
        + fixed(name, 8)
        + fixed("SASDATA", 8)
        + fixed("9.4", 8)
        + fixed("LINUX", 8)
        + fixed("", 24)
        + fixed("01JAN24:00:00:00", 16),
    )
    push_record(
        out,
        fixed("01JAN24:00:00:00", 16)
        + fixed("", 16)
        + fixed("Parity fixture", 40)
        + fixed("    DATA", 8),
    )
    header = bytearray(b"HEADER RECORD*******NAMESTR HEADER RECORD!!!!!!!000000")
    header.extend(f"{len(columns):04d}".encode("ascii"))
    header.extend(b"00000000000000000000  ")
    push_record(out, bytes(header))

    position = 0
    namestrs = bytearray()
    for index, column in enumerate(columns):
        record = bytearray(140)
        record[0:2] = struct.pack(">h", 2)
        record[4:6] = struct.pack(">h", column["length"])
        record[6:8] = struct.pack(">h", index + 1)
        record[8:16] = fixed(column["name"], 8)
        record[16:56] = fixed(column.get("label", ""), 40)
        record[84:88] = struct.pack(">i", position)
        position += column["length"]
        namestrs.extend(record)
    while len(namestrs) % 80:
        namestrs.extend(b" ")
    out.extend(namestrs)
    push_record(
        out,
        b"HEADER RECORD*******OBS     HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    )
    for row in rows:
        for column, value in zip(columns, row):
            out.extend(fixed(value, column["length"]))
    while len(out) % 80:
        out.extend(b" ")
    return bytes(out)


DEFINE_XML = """<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
<def:Standards>
  <def:Standard OID="STD.1" Name="STDTMIG" Type="IG" Version="3.4"/>
  <def:Standard OID="STD.2" Name="SDTMIG-MD" Type="IG" Version="1.0"/>
</def:Standards>
<ItemGroupDef OID="IG.DM" Name="DM" def:StandardOID="STD.1"/>
<ItemGroupDef OID="IG.MD" Name="MD" def:StandardOID="STD.2"/>
</MetaDataVersion></Study></ODM>"""

RULE = """Core:
  Id: CORE-T09-PARITY
  Version: "1"
  Status: Draft
Description: CLI/Python multi-IG parity fixture
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Variable Metadata Check against Library Metadata
Sensitivity: Record
Scope:
  Classes:
    Include: [ALL]
  Domains:
    Include: [ALL]
Outcome:
  Message: unresolved library variable
  Output Variables: [variable_name]
Check:
  all:
    - name: library_variable_name
      operator: empty
"""

CLASS_RULE = """Core:
  Id: CORE-T09-CLASS
  Version: "1"
  Status: Draft
Description: dataset class completion probe
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes:
    Include: [FINDINGS]
  Domains:
    Include: [DM, MD]
Outcome:
  Message: impossible probe value
  Output Variables: [PROBE]
Check:
  all:
    - name: PROBE
      operator: equal_to
      value: __NEVER__
      value_is_literal: true
"""


def library(version, href, class_name, dataset, variables):
    return json.dumps(
        {
            "version": version,
            "_links": {"self": {"href": f"/mdr/{href}"}},
            "classes": [
                {
                    "name": class_name,
                    "ordinal": "1",
                    "datasets": [
                        {
                            "name": dataset,
                            "ordinal": "1",
                            "label": dataset,
                            "datasetVariables": [
                                {"name": variable, "ordinal": str(index), "core": "Req"}
                                for index, variable in enumerate(variables, 1)
                            ],
                        }
                    ],
                }
            ],
        },
        separators=(",", ":"),
    )


SDTMIG = library("3.4", "sdtmig/3-4", "Special-Purpose", "DM", ["STUDYID", "PROBE"])
SDTMIG_MD = library("1.0", "sdtmig-md/1-0", "Findings", "MD", ["MDTEST", "PROBE"])


def dataset_json(name, columns, row):
    return json.dumps(
        {
            "datasetJSONVersion": "1.1.0",
            "itemGroupOID": f"IG.{name}",
            "records": 1,
            "name": name,
            "columns": [
                {"itemOID": f"IT.{column}", "name": column, "dataType": "string"}
                for column in columns
            ],
            "rows": [row],
        },
        separators=(",", ":"),
    )


def write_catalog(root, *, sdtmig, md):
    (root / "library").mkdir()
    standards = []
    if sdtmig:
        (root / "library" / "sdtmig.json").write_text(SDTMIG)
        standards.append(
            {"standard": "sdtmig", "version": "3.4", "ig_path": "library/sdtmig.json"}
        )
    if md:
        (root / "library" / "sdtmig-md.json").write_text(SDTMIG_MD)
        standards.append(
            {
                "standard": "sdtmig-md",
                "version": "1.0",
                "ig_path": "library/sdtmig-md.json",
            }
        )
    (root / "index.json").write_text(
        json.dumps({"schema_version": 1, "standards": standards}, indent=2)
    )


def cli_report(payload, rule_id, dataset):
    rule = next(rule for rule in payload["Rules_Report"] if rule["core_id"] == rule_id)
    reports = rule["reports"]
    return next(report for report in reports if report["dataset"] == dataset)


def cli_variables(payload, dataset):
    return [
        entry["variable_name"]
        for entry in payload["Issue_Details"]
        if entry["dataset"] == dataset and entry["core_id"] == "CORE-T09-PARITY"
    ]


class CliPythonParityTest(unittest.TestCase):
    def run_scenario(self, root, scenario):
        submission = root / "submission"
        submission.mkdir()
        dm_path = submission / "dm.xpt"
        dm_path.write_bytes(
            write_xpt(
                "DM",
                [
                    {"name": "STUDYID", "label": "Study Identifier", "length": 8},
                    {"name": "PROBE", "label": "Probe", "length": 8},
                ],
                [["S1", "OK"]],
            )
        )
        md_path = submission / "md.json"
        md_path.write_text(dataset_json("MD", ["MDTEST", "MDEXTRA", "PROBE"], ["A", "B", "OK"]))
        define_path = root / "define.xml"
        define_path.write_text(DEFINE_XML)
        rules_dir = root / "rules"
        rules_dir.mkdir()
        (rules_dir / "01-main.yml").write_text(RULE)
        (rules_dir / "02-class.yml").write_text(CLASS_RULE)

        catalog = root / "catalog"
        catalog.mkdir()
        include_default = scenario in {"registered", "fallback"}
        include_additional = scenario in {"registered", "missing"}
        write_catalog(catalog, sdtmig=include_default, md=include_additional)

        args = [
            str(BINARY),
            "validate",
            "-dp",
            str(dm_path),
            "-dp",
            str(md_path),
            "-dxp",
            str(define_path),
            "-lr",
            str(rules_dir),
            "-ca",
            str(catalog),
        ]
        if include_default:
            args.extend(["-s", "sdtmig", "-v", "3.4"])
        completed = subprocess.run(args, capture_output=True, text=True, check=False)
        self.assertEqual(completed.returncode, 0, completed.stderr)
        self.assertEqual(completed.stderr, "")
        envelope = json.loads(completed.stdout)
        payload = envelope["payload"]

        libraries = {}
        if include_default:
            libraries["library"] = LibraryMetadata.from_json("sdtmig", "3.4", SDTMIG)
        additional = []
        if include_additional:
            additional.append(
                LibraryMetadata.from_json("sdtmig-md", "1.0", SDTMIG_MD)
            )
        references = ReferenceData(
            define=DefineMetadata.from_xml(DEFINE_XML),
            additional_libraries=additional,
            **libraries,
        )
        tables = [read_dataset(dm_path), read_dataset(md_path)]
        python_result = evaluate_rule(RULE, tables, references=references)
        python_class_result = evaluate_rule(CLASS_RULE, tables, references=references)
        self.assertEqual(python_result.status, "accepted")
        self.assertEqual(python_class_result.status, "accepted")

        for rule_id, result in (
            ("CORE-T09-PARITY", python_result),
            ("CORE-T09-CLASS", python_class_result),
        ):
            for name in ("DM", "MD"):
                cli = cli_report(payload, rule_id, name)
                python = next(report for report in result.reports if report.name == name)
                self.assertEqual(cli["status"], python.status, (scenario, rule_id, name, cli, python))
                self.assertEqual(cli["outcome"], python.outcome, (scenario, rule_id, name, cli, python))
                cli_code = (cli["diagnostic"] or {}).get("code")
                python_code = None if python.diagnostic is None else python.diagnostic.code
                self.assertEqual(cli_code, python_code, (scenario, rule_id, name, cli, python))
        for name in ("DM", "MD"):
            python = next(report for report in python_result.reports if report.name == name)
            self.assertEqual(
                cli_variables(payload, name),
                [finding.variable_name for finding in python.findings],
                (scenario, name),
            )
        return python_result, python_class_result

    def test_cli_and_python_multi_ig_resolution_and_findings_are_identical(self):
        if not BINARY.is_file():
            self.skipTest("target/debug/core-rs has not been built")

        scenarios = {
            "registered": {"DM": "skip", "MD": "pass"},
            "fallback": {"DM": "skip", "MD": "skip"},
            "missing": {"DM": "skip", "MD": "pass"},
        }
        for scenario, class_outcomes in scenarios.items():
            with self.subTest(scenario=scenario), tempfile.TemporaryDirectory() as tmp:
                result, class_result = self.run_scenario(pathlib.Path(tmp), scenario)
                python_class_outcomes = {
                    report.name: report.outcome for report in class_result.reports
                }
                self.assertEqual(python_class_outcomes, class_outcomes)

                if scenario == "registered":
                    dm, md = result.reports
                    self.assertEqual((dm.status, dm.outcome), ("succeeded", "pass"))
                    self.assertEqual((md.status, md.outcome), ("succeeded", "fail"))
                    self.assertEqual(
                        [finding.variable_name for finding in md.findings], ["MDEXTRA"]
                    )
                elif scenario == "fallback":
                    md = result.reports[1]
                    self.assertEqual((md.status, md.outcome), ("succeeded", "fail"))
                    self.assertEqual(
                        set(finding.variable_name for finding in md.findings),
                        {"MDTEST", "MDEXTRA", "PROBE"},
                    )
                else:
                    dm, md = result.reports
                    self.assertEqual(dm.status, "incomplete")
                    self.assertEqual(dm.diagnostic.code, "missing_library")
                    self.assertIn("sdtmig", dm.diagnostic.message)
                    self.assertEqual((md.status, md.outcome), ("succeeded", "fail"))


if __name__ == "__main__":
    unittest.main()

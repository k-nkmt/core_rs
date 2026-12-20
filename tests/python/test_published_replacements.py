import json
import sys
import tempfile
import unittest
from decimal import Decimal
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))

from published_inputs import Case, run_case
from published_replacements import stage_case


class PublishedReplacementStagingTests(unittest.TestCase):
    def test_workspace_copies_inputs_and_overlays_replacements_without_touching_originals(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            upstream = root / "upstream"
            case_directory = upstream / "CORE-000001" / "negative" / "01"
            data = case_directory / "data"
            data.mkdir(parents=True)
            original_rule = upstream / "CORE-000001" / "rule.yml"
            original_rule.write_text("original rule", encoding="utf-8")
            original_workbook = data / "input.xlsx"
            original_workbook.write_bytes(b"original workbook")

            replacements = root / "replacements"
            replacement_workbook = (
                replacements / "files" / "CORE-000001" / "negative" / "01" / "data" / "input.xlsx"
            )
            replacement_workbook.parent.mkdir(parents=True)
            replacement_workbook.write_bytes(b"corrected workbook")
            manifest_path = replacements / "manifest.json"
            manifest_path.write_text(json.dumps({
                "files": [{
                    "path": "CORE-000001/negative/01/data/input.xlsx",
                    "replacement": "files/CORE-000001/negative/01/data/input.xlsx",
                    "kind": "workbook",
                    "effect": "input",
                    "reason": "documented correction",
                }],
            }), encoding="utf-8")

            case = Case(case_directory, "CORE-000001", "negative")
            with stage_case(case, manifest_path=manifest_path) as staged:
                self.assertEqual((staged.rule_directory / "rule.yml").read_text(encoding="utf-8"), "original rule")
                self.assertEqual((staged.case_directory / "data" / "input.xlsx").read_bytes(), b"corrected workbook")
                self.assertEqual(len(staged.applications), 1)
                application = staged.applications[0]
                self.assertEqual(application.effect, "input")
                self.assertEqual(application.original, original_workbook)
                self.assertEqual(application.replacement, replacement_workbook)
                self.assertEqual(staged.content_source(staged.case_directory / "data" / "input.xlsx"), replacement_workbook)

            self.assertEqual(original_rule.read_text(encoding="utf-8"), "original rule")
            self.assertEqual(original_workbook.read_bytes(), b"original workbook")
            self.assertFalse(staged.effective_root.exists())

    def test_workspace_removes_a_retired_duplicate_input(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            upstream = root / "upstream"
            case_directory = upstream / "CORE-000001" / "negative" / "01"
            data = case_directory / "data"
            data.mkdir(parents=True)
            (upstream / "CORE-000001" / "rule.yml").write_text("rule", encoding="utf-8")
            retired = data / "duplicate.xlsx"
            retained = data / "retained.xlsx"
            retired.write_bytes(b"duplicate")
            retained.write_bytes(b"retained")

            replacements = root / "replacements"
            replacements.mkdir()
            manifest_path = replacements / "manifest.json"
            manifest_path.write_text(json.dumps({
                "files": [{
                    "path": "CORE-000001/negative/01/data/duplicate.xlsx",
                    "remove": True,
                    "kind": "workbook",
                    "effect": "assembly",
                    "reason": "retain the parse-identical duplicate",
                }],
            }), encoding="utf-8")

            case = Case(case_directory, "CORE-000001", "negative")
            with stage_case(case, manifest_path=manifest_path) as staged:
                self.assertFalse((staged.case_directory / "data" / "duplicate.xlsx").exists())
                self.assertEqual((staged.case_directory / "data" / "retained.xlsx").read_bytes(), b"retained")
                self.assertEqual(staged.applications[0].effect, "assembly")

            self.assertTrue(retired.exists())
            self.assertTrue(retained.exists())

    def test_run_case_consumes_rule_and_workbook_overlay_files(self):
        repo = Path(__file__).resolve().parents[2]
        upstream = repo / "upstream" / "sdtm_rules"
        replacements_manifest = repo / "tests" / "fixtures" / "published_replacements" / "manifest.json"
        if not upstream.is_dir() or not replacements_manifest.is_file():
            raise unittest.SkipTest("pinned upstream tree or published replacements are not present")
        options = SimpleNamespace(
            root=upstream, ct_dir=None, library_dir=None, ct_catalog=None,
            meddra_dir=None, whodrug_dir=None,
        )

        rule_case = Case(upstream / "CORE-000133" / "negative" / "01", "CORE-000133", "negative")
        effective_rule = []
        record, _, _ = run_case(rule_case, options, effective_rule=effective_rule)
        self.assertIn("rule_correction", record)
        self.assertEqual(len(effective_rule), 1)
        lines = effective_rule[0].splitlines()
        self.assertEqual(lines[16], "                Item: --STRESU")
        self.assertEqual(lines[17], "            Origin: SDTM and SDTMIG Conformance Rules")

        workbook_case = Case(upstream / "CORE-000239" / "negative" / "01", "CORE-000239", "negative")
        record, sheets, _ = run_case(workbook_case, options)
        self.assertIn("annotation_replacement", record)
        self.assertEqual(sheets["Validation"][3]["F"], "2012-11-30")

    def test_rule_and_define_replacement_files_carry_only_the_documented_defect_fix(self):
        repo = Path(__file__).resolve().parents[2]
        upstream = repo / "upstream" / "sdtm_rules"
        replacements = repo / "tests" / "fixtures" / "published_replacements"
        if not upstream.is_dir() or not (replacements / "manifest.json").is_file():
            raise unittest.SkipTest("pinned upstream tree or published replacements are not present")
        manifest = json.loads((replacements / "manifest.json").read_text(encoding="utf-8"))
        entries = {entry["path"]: entry for entry in manifest["files"]}

        race_rule = "CORE-000846/CG0531.126495f2-08b5-4d3e-a1df-320cccd80582.yml"
        original = (upstream / race_rule).read_text(encoding="utf-8").splitlines()
        corrected = (replacements / entries[race_rule]["replacement"]).read_text(encoding="utf-8").splitlines()
        self.assertEqual(len(original), len(corrected))
        changed = [index for index, pair in enumerate(zip(original, corrected), 1) if pair[0] != pair[1]]
        self.assertEqual(changed, [57])
        self.assertEqual(original[56], "      QNAM: RACE%")
        self.assertEqual(corrected[56], '      QNAM: "RACE&"')

        duplicate_rule = "CORE-000133/CG0426,TIG0580.4df36a40-f05f-4e15-ad75-83708bccfce7.yml"
        original = (upstream / duplicate_rule).read_text(encoding="utf-8").splitlines()
        corrected = (replacements / entries[duplicate_rule]["replacement"]).read_text(encoding="utf-8").splitlines()
        self.assertEqual(len(corrected), len(original) - 1)
        self.assertEqual(original[16], "                Item: --STRESU")
        self.assertEqual(original[17], "                Item: --STRESU")
        self.assertEqual(corrected[16], "                Item: --STRESU")
        self.assertEqual(corrected[17], "            Origin: SDTM and SDTMIG Conformance Rules")
        self.assertEqual(corrected, original[:17] + original[18:])

        structural_define_cases = (
            ("CORE-002023", "CE"), ("CORE-002025", "EG"),
            ("CORE-002027", "PC"), ("CORE-002028", "PP"),
        )
        structural_paths = {
            f"{case}/{polarity}/01/data/define.xml"
            for case, _domain in structural_define_cases
            for polarity in ("negative", "positive")
        } | {
            f"{case}/positive/02/data/define.xml"
            for case, _domain in structural_define_cases
        } | {
            f"{case}/positive/02/data/define.xml"
            for case in ("CORE-002006", "CORE-002030")
        }
        import xml.etree.ElementTree as ET
        for path, entry in entries.items():
            if entry["kind"] != "define":
                continue
            with self.subTest(path=path):
                original_bytes = (upstream / path).read_bytes()
                corrected_bytes = (replacements / entry["replacement"]).read_bytes()
                if path.startswith("CORE-001081/"):
                    old = b'<ItemDef OID="IT.XD.DDLNKID" Name="DDLNKID" DataType="text" Length="50" SASFieldName="DDLNKID">'
                    self.assertEqual(original_bytes.count(old), 1)
                    self.assertEqual(corrected_bytes, original_bytes.replace(old, old.replace(b"DDLNKID", b"XDLNKID")))
                    continue
                if path in structural_paths:
                    root = ET.fromstring(corrected_bytes)
                    itemdefs = {
                        element.get("OID")
                        for element in root.iter()
                        if element.tag.endswith("ItemDef")
                    }
                    missing = [
                        element.get("ItemOID")
                        for element in root.iter()
                        if element.tag.endswith("ItemRef")
                        and element.get("ItemOID") not in itemdefs
                    ]
                    self.assertEqual(missing, [])
                    self.assertGreater(len(corrected_bytes), len(original_bytes))
                    continue
                self.assertEqual(original_bytes.count(b'ItemDef OID="IT.DM.RACE"'), 2)
                self.assertEqual(corrected_bytes.count(b'ItemDef OID="IT.DM.RACE"'), 1)
                self.assertLess(len(corrected_bytes), len(original_bytes))

    def test_registered_replacements_mirror_upstream_layout_and_workbook_edits_verify(self):
        repo = Path(__file__).resolve().parents[2]
        upstream = repo / "upstream" / "sdtm_rules"
        replacements = repo / "tests" / "fixtures" / "published_replacements"
        if not upstream.is_dir() or not (replacements / "manifest.json").is_file():
            raise unittest.SkipTest("pinned upstream tree or published replacements are not present")
        from published_workbook import workbook as parse_workbook
        from make_workbook_replacements import verify, workbook_effect

        replacements = repo / "tests" / "fixtures" / "published_replacements"
        manifest = json.loads(
            (replacements / "manifest.json").read_text(encoding="utf-8"), parse_float=Decimal
        )
        self.assertEqual(
            manifest["upstream"]["revision"],
            "94963e01df448f05bdbbc43a482661d4f30f7dac",
        )
        entries = manifest["files"]
        self.assertEqual(len(entries), 108)
        kinds = {}
        effects = {}
        for entry in entries:
            kinds[entry["kind"]] = kinds.get(entry["kind"], 0) + 1
            effects[entry["effect"]] = effects.get(entry["effect"], 0) + 1
        self.assertEqual(kinds, {"workbook": 67, "define": 35, "rule": 6})
        self.assertEqual(effects, {"input": 53, "assembly": 24, "annotation": 25, "rule": 6})
        for entry in entries:
            with self.subTest(path=entry["path"]):
                original = upstream / entry["path"]
                self.assertTrue(original.is_file())
                if entry.get("remove"):
                    self.assertNotIn("replacement", entry)
                    continue
                self.assertEqual(entry["replacement"], "files/" + entry["path"])
                replacement = replacements / entry["replacement"]
                self.assertTrue(replacement.is_file())
                if entry["kind"] == "workbook":
                    original_sheets = parse_workbook(original)
                    corrected_sheets = parse_workbook(replacement)
                    problems = verify(original_sheets, corrected_sheets, entry["edits"])
                    self.assertEqual(problems, [])
                    self.assertEqual(
                        entry["effect"], workbook_effect(original_sheets, corrected_sheets, entry["edits"])
                    )

                    if entry["path"].startswith("CORE-000597/positive/01/"):
                        self.assertEqual(sorted(corrected_sheets["Validation"]), [1])
                    if entry["path"].startswith("CORE-000778/negative/01/"):
                        self.assertEqual(corrected_sheets["apdm.xpt"][1]["AB"], "APID")
                        self.assertEqual(corrected_sheets["apdrug1ex.xpt"][1]["S"], "APID")
                        self.assertEqual(corrected_sheets["apdm.xpt"][3]["AB"], "Char")
                    if entry["path"].startswith("CORE-000786/negative/01/"):
                        self.assertEqual([corrected_sheets["ti.xpt"][row]["B"] for row in (5, 6, 7)], ["TI"] * 3)

    def test_workspace_rejects_replacement_paths_escaping_the_effective_tree(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            upstream = root / "upstream"
            case_directory = upstream / "CORE-000001" / "negative" / "01"
            (case_directory / "data").mkdir(parents=True)
            (upstream / "CORE-000001" / "rule.yml").write_text("rule", encoding="utf-8")
            replacements = root / "replacements"
            replacements.mkdir()
            manifest_path = replacements / "manifest.json"
            manifest_path.write_text(json.dumps({
                "files": [{
                    "path": "CORE-000001/negative/01/data/../data/input.xlsx",
                    "remove": True,
                    "kind": "workbook",
                    "effect": "assembly",
                    "reason": "invalid path",
                }],
            }), encoding="utf-8")
            case = Case(case_directory, "CORE-000001", "negative")
            with self.assertRaises(ValueError):
                with stage_case(case, manifest_path=manifest_path):
                    pass


if __name__ == "__main__":
    unittest.main()

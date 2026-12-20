import sys
import tempfile
import unittest
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))

from published_workbook import dataset_rows, workbook
from published_vlm_expectation import proven_row_skips, vlm_expectations


DEFINE = """<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S"><MetaDataVersion OID="M">
    <ItemGroupDef OID="IG.RS" Name="RS">
      <ItemRef ItemOID="IT.RS.RSCAT"/><ItemRef ItemOID="IT.RS.RSTESTCD"/><ItemRef ItemOID="IT.RS.RSEVAL"/>
    </ItemGroupDef>
    <ItemDef OID="IT.RS.RSCAT" Name="RSCAT"><def:ValueListRef ValueListOID="VL.RSCAT"/></ItemDef>
    <ItemDef OID="IT.RS.RSTESTCD" Name="RSTESTCD"/><ItemDef OID="IT.RS.RSEVAL" Name="RSEVAL"/>
    <ItemDef OID="IT.RS.RSCAT.CC" Name="RSCAT"><CodeListRef CodeListOID="CL.CC"/></ItemDef>
    <ItemDef OID="IT.RS.RSCAT.ONC" Name="RSCAT"><CodeListRef CodeListOID="CL.ONC"/></ItemDef>
    <CodeList OID="CL.CC"><Alias Context="nci:ExtCodeID" Name="C1"/></CodeList>
    <CodeList OID="CL.ONC"><Alias Context="nci:ExtCodeID" Name="C2"/></CodeList>
    <def:ValueListDef OID="VL.RSCAT">
      <ItemRef ItemOID="IT.RS.RSCAT.CC" OrderNumber="2"><def:WhereClauseRef WhereClauseOID="WC.CC"/></ItemRef>
      <ItemRef ItemOID="IT.RS.RSCAT.ONC" OrderNumber="1"><def:WhereClauseRef WhereClauseOID="WC.ONC"/></ItemRef>
    </def:ValueListDef>
    <def:WhereClauseDef OID="WC.CC"><RangeCheck Comparator="IN" def:ItemOID="IT.RS.RSTESTCD">
      <CheckValue>HAMD101</CheckValue><CheckValue>HAMD102</CheckValue>
    </RangeCheck></def:WhereClauseDef>
    <def:WhereClauseDef OID="WC.ONC"><RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
      <CheckValue>OVRLRESP</CheckValue>
    </RangeCheck></def:WhereClauseDef>
  </MetaDataVersion></Study>
</ODM>
"""


def rule(sibling=None):
    return {
        "Rule Type": "Value Check against Define XML VLM",
        "Sensitivity": "Record",
        "Scope": {"Classes": {"Include": ["ALL"]}, "Domains": {"Include": ["RS"]}},
        "Outcome": {"Output Variables": ["RSEVAL"]},
        "Check": {"all": [
            {"name": "variable_name", "operator": "equal_to", "value": "RSCAT", "value_is_literal": True},
            {"name": "define_vlm_ccode", "operator": "equal_to", "value": "C1", "value_is_literal": True},
            sibling or {"name": "RSEVAL", "operator": "non_empty"},
        ]},
    }


def sheets(*, testcd=True, sibling=True, tests=("HAMD101", "HAMD102", "OVRLRESP")):
    columns = {}
    if testcd:
        columns["A"] = "RSTESTCD"
    columns["B"] = "RSCAT"
    if sibling:
        columns["C"] = "RSEVAL"
    rows = {1: columns, 2: {}, 3: {col: "Char" for col in columns}}
    for index, test in enumerate(tests, 5):
        row = {"B": "HAMD 17" if test.startswith("HAMD") else "RECIST 1.1"}
        if testcd:
            row["A"] = test
        if sibling:
            row["C"] = "PERSON A" if index == 5 else None
        rows[index] = row
    return {
        "Datasets": {1: {"A": "Filename"}, 2: {"A": "rs.xpt"}},
        "rs.xpt": rows,
    }


def evaluate(case_sheets, case_rule=None, define=DEFINE, domain="RS"):
    with tempfile.TemporaryDirectory() as temporary:
        path = Path(temporary) / "define.xml"
        path.write_text(define, encoding="utf-8")
        return vlm_expectations(
            case_rule or rule(), case_sheets, {"rs.xpt": [5, 6, 7]},
            {"rs.xpt": {"domain": domain}}, ["rs.xpt"],
            [{"id": "define", "files": [str(path)]}],
        )


class PublishedVlmExpectationTests(unittest.TestCase):
    def test_eq_in_codelist_item_order_and_non_empty_are_independent(self):
        expectation = evaluate(sheets())["rs.xpt"]
        self.assertEqual(expectation.outcome, "fail")
        self.assertEqual(expectation.applicable_rows, (1, 2, 3))
        self.assertEqual(expectation.failing_rows, (1,))
        self.assertEqual(expectation.indeterminate_rows, ())
        # Document order, not OrderNumber order, is the lane order.
        self.assertEqual(expectation.item_oids, ("IT.RS.RSCAT.CC", "IT.RS.RSCAT.ONC"))
        fallback = evaluate(sheets(), define=DEFINE.replace("def:ItemOID", "ItemOID"))["rs.xpt"]
        self.assertEqual((fallback.outcome, fallback.failing_rows), ("fail", (1,)))

    def test_missing_check_sibling_proves_row_level_indeterminacy(self):
        expectation = evaluate(sheets(sibling=False))["rs.xpt"]
        self.assertEqual(expectation.outcome, "skip")
        self.assertEqual(expectation.applicable_rows, (1, 2, 3))
        self.assertEqual(expectation.indeterminate_rows, (1, 2, 3))
        self.assertEqual(expectation.missing_check_columns, ("RSEVAL",))
        self.assertEqual(proven_row_skips({"rs.xpt": expectation}), ("rs.xpt",))

    def test_codelist_nci_extcodeid_mismatch_is_a_true_pass(self):
        outcome = evaluate(sheets(), define=DEFINE.replace('Name="C1"', 'Name="C9"'))["rs.xpt"]
        self.assertEqual((outcome.outcome, outcome.failing_rows, outcome.indeterminate_rows), ("pass", (), ()))

    def test_simple_literal_sibling_comparison(self):
        leaf = {"name": "RSEVAL", "operator": "equal_to", "value": "PERSON A", "value_is_literal": True}
        outcome = evaluate(sheets(), rule(sibling=leaf))["rs.xpt"]
        self.assertEqual((outcome.outcome, outcome.failing_rows), ("fail", (1,)))

    def test_empty_sibling_comparison(self):
        outcome = evaluate(sheets(), rule(sibling={"name": "RSEVAL", "operator": "empty"}))["rs.xpt"]
        self.assertEqual((outcome.outcome, outcome.failing_rows), ("fail", (2,)))

    def test_prefixed_sibling_requires_a_domain_for_expansion(self):
        prefixed = rule({"name": "--EVAL", "operator": "non_empty"})
        self.assertEqual(evaluate(sheets(), prefixed)["rs.xpt"].outcome, "fail")
        self.assertEqual(evaluate(sheets(), prefixed, domain=None), {})

    def test_float_check_value_rejects_python_only_underscore_syntax(self):
        case_sheets = sheets()
        case_sheets["rs.xpt"][3]["A"] = "Num"
        for row in (5, 6, 7):
            case_sheets["rs.xpt"][row]["A"] = 10.0
        numeric = DEFINE.replace(
            "HAMD101</CheckValue><CheckValue>HAMD102", "10</CheckValue><CheckValue>2",
        ).replace("OVRLRESP", "3")
        self.assertIn("rs.xpt", evaluate(case_sheets, define=numeric))
        underscored = numeric.replace("<CheckValue>10</CheckValue>", "<CheckValue>1_0</CheckValue>", 1)
        self.assertEqual(evaluate(case_sheets, define=underscored), {})
        non_ascii = numeric.replace("<CheckValue>10</CheckValue>", "<CheckValue>１０</CheckValue>", 1)
        self.assertEqual(evaluate(case_sheets, define=non_ascii), {})

    def test_abstains_instead_of_assuming_applicability_or_shape(self):
        for label, case_sheets, define in (
            ("missing where column", sheets(testcd=False), DEFINE),
            ("unsupported comparator", sheets(), DEFINE.replace('Comparator="IN"', 'Comparator="NE"', 1)),
            ("missing where reference", sheets(), DEFINE.replace('WhereClauseOID="WC.CC"', 'WhereClauseOID="WC.MISSING"')),
            ("ambiguous item reference", sheets(), DEFINE.replace(
                '<ItemDef OID="IT.RS.RSCAT.CC" Name="RSCAT"><CodeListRef CodeListOID="CL.CC"/></ItemDef>',
                '<ItemDef OID="IT.RS.RSCAT.CC" Name="RSCAT"><CodeListRef CodeListOID="CL.CC"/></ItemDef>'
                '<ItemDef OID="IT.RS.RSCAT.CC" Name="RSCAT"/>',
            )),
            ("VLM item is not the selected variable", sheets(), DEFINE.replace(
                '<ItemDef OID="IT.RS.RSCAT.CC" Name="RSCAT"><CodeListRef CodeListOID="CL.CC"/></ItemDef>',
                '<ItemDef OID="IT.RS.RSCAT.CC" Name="OTHER"><CodeListRef CodeListOID="CL.CC"/></ItemDef>',
            )),
            ("ambiguous codelist reference", sheets(), DEFINE.replace(
                '<ItemDef OID="IT.RS.RSCAT.CC" Name="RSCAT"><CodeListRef CodeListOID="CL.CC"/></ItemDef>',
                '<ItemDef OID="IT.RS.RSCAT.CC" Name="RSCAT"><CodeListRef CodeListOID="CL.CC"/>'
                '<CodeListRef CodeListOID="CL.CC"/></ItemDef>',
            )),
            ("ambiguous NCI aliases", sheets(), DEFINE.replace(
                '<CodeList OID="CL.CC"><Alias Context="nci:ExtCodeID" Name="C1"/></CodeList>',
                '<CodeList OID="CL.CC"><Alias Context="nci:ExtCodeID" Name="C1"/>'
                '<Alias Context="nci:ExtCodeID" Name="C1"/></CodeList>',
            )),
            ("no applicable rows", sheets(tests=("OTHER", "OTHER", "OTHER")), DEFINE),
            ("zero rows", sheets(tests=()), DEFINE),
        ):
            with self.subTest(label=label):
                self.assertEqual(evaluate(case_sheets, define=define), {})
        unsupported = rule()
        unsupported["Check"]["all"].pop(1)
        self.assertEqual(evaluate(sheets(), unsupported), {})

    def test_published_fixture_facts_are_read_from_workbooks_and_define(self):
        if not Path("upstream/sdtm_rules").is_dir() \
                or not Path("tests/fixtures/published_replacements/files").is_dir():
            raise unittest.SkipTest("pinned upstream tree or published replacements are not present")
        expected = {
            "positive/01": ("pass", (), ()),
            "positive/02": ("skip", (1, 2, 3, 4), ()),
            "positive/03": ("pass", (), ()),
            "negative/01": ("fail", (), (1, 4)),
        }
        for rule_id in ("CORE-002126", "CORE-002127"):
            rule_path = next((Path("upstream/sdtm_rules") / rule_id).glob("*.yml"))
            definition = yaml.safe_load(rule_path.read_text(encoding="utf-8-sig"))
            for case, (outcome, indeterminate, failing) in expected.items():
                with self.subTest(rule_id=rule_id, case=case):
                    workbook_path = next((Path("upstream/sdtm_rules") / rule_id / case / "data").glob("*.xlsx"))
                    source = workbook(workbook_path)
                    rows = {"rs.xpt": dataset_rows(source["rs.xpt"])[1]}
                    define = (Path("tests/fixtures/published_replacements/files")
                              / rule_id / case / "data" / "define.xml").resolve()
                    result = vlm_expectations(
                        definition, source, rows, {"rs.xpt": {"domain": "RS"}}, ["rs.xpt"],
                        [{"id": "define", "files": [str(define)]}],
                    )["rs.xpt"]
                    self.assertEqual(result.outcome, outcome)
                    self.assertEqual(result.applicable_rows, (1, 2, 3, 4))
                    self.assertEqual(result.indeterminate_rows, indeterminate)
                    self.assertEqual(result.failing_rows, failing)


if __name__ == "__main__":
    unittest.main()

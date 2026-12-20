"""Independent comparator support for static `get_codelist_attributes`.

The published-rule strict comparator re-derives Record expectations
from the source workbook and the pinned CT packages alone.  A static
conditioned CT read — no row-keyed or fixed version and no explicit
package list — binds the term submission values of the matching
codelists in the workbook-selected packages: package order, then
document order, first occurrence deduplicated.  When the Library
sheet selects no CT package, every loaded body merges.  The
`is_not_contained_by` leaf then tests whole-cell byte-exact
membership, and null or empty cells fail the negative leaf.
"""

import json
import sys
import tempfile
import unittest
from decimal import Decimal
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))

import pyarrow as pa

from published_row_eval import _ct_context, evaluate_operations, orthogonal_record_expectation
from published_strict import assess_strict


def ct_document(codelists):
    """One small CT package document from `(code, submission, [term values])` triples."""
    return json.dumps({
        "version": "2025-03-28",
        "codelists": [
            {
                "conceptId": code,
                "submissionValue": submission,
                "extensible": "true",
                "terms": [
                    {"conceptId": f"C{position}", "submissionValue": value}
                    for position, value in enumerate(values, 1)
                ],
            }
            for code, submission, values in codelists
        ],
    })


def write_ct(directory, package, codelists):
    """Write one CT package body and return its reference entry."""
    path = Path(directory) / f"{package}.json"
    path.write_text(ct_document(codelists))
    return {"id": package, "files": [str(path)]}


def library_sheet(*versions):
    """A Library sheet selecting the given CT versions in row order."""
    rows = {
        1: {"A": "Product", "B": "Version"},
        2: {"A": "sdtmig", "B": "3-4"},
    }
    for index, version in enumerate(versions, 3):
        rows[index] = {"A": "sdtmct", "B": version}
    return {"Library": rows}


def pkunit_operation(**overrides):
    operation = {
        "ct_attribute": "Term Signification",
        "id": "$PKUNIT",
        "operator": "get_codelist_attributes",
        "name": "PKUNIT",
        "ct_conditions": [{"Codelist Code": "C85494"}],
    }
    operation.update(overrides)
    return operation


def bind(operations, ct=None):
    """Bind operations over a one-row PP target through the public seam."""
    tables = {"pp.xpt": pa.table({"PPORRESU": pa.array(["mg"], type=pa.string())})}
    metadata = {"pp.xpt": {"domain": "PP"}}
    return evaluate_operations(operations, "pp.xpt", tables, metadata, ct=ct)


class CodelistAttributeBindingTests(unittest.TestCase):
    """The static CT read bound through `evaluate_operations`."""

    def test_selected_package_terms_bind_in_document_order(self):
        with tempfile.TemporaryDirectory() as temporary:
            reference = write_ct(temporary, "sdtmct-2025-03-28", [
                ("C85494", "PKUNIT", ["mg", "g", "kg"]),
                ("C66734", "DOMAIN", ["AE", "CM"]),
            ])
            sheets = library_sheet("2025-03-28")
            ct = _ct_context(sheets, [reference])
            bindings = bind([pkunit_operation()], ct=ct)
        self.assertIsNotNone(bindings)
        self.assertEqual(bindings["$PKUNIT"], {"kind": "list", "values": ["mg", "g", "kg"]})

    def test_selection_restricts_the_read_to_the_selected_package(self):
        with tempfile.TemporaryDirectory() as temporary:
            older = write_ct(temporary, "sdtmct-2024-09-27", [
                ("C85494", "PKUNIT", ["mg", "g"]),
            ])
            newer = write_ct(temporary, "sdtmct-2025-03-28", [
                ("C85494", "PKUNIT", ["mg", "g", "kg"]),
            ])
            # Both bodies load, but the Library sheet selects only the older
            # one — "kg" is not a member, mirroring the engine's precedence.
            sheets = library_sheet("2024-09-27")
            ct = _ct_context(sheets, [older, newer])
            bindings = bind([pkunit_operation()], ct=ct)
        self.assertEqual(bindings["$PKUNIT"]["values"], ["mg", "g"])

    def test_unselected_read_merges_every_loaded_body_in_order(self):
        with tempfile.TemporaryDirectory() as temporary:
            older = write_ct(temporary, "sdtmct-2024-09-27", [
                ("C85494", "PKUNIT", ["mg", "g"]),
            ])
            newer = write_ct(temporary, "sdtmct-2025-03-28", [
                ("C85494", "PKUNIT", ["mg", "kg", "g"]),
            ])
            # A Library sheet without CT rows leaves the selection empty:
            # every loaded body merges in reference order, first occurrence
            # deduplicated across the packages.
            sheets = {"Library": {1: {"A": "Product", "B": "Version"}, 2: {"A": "sdtmig", "B": "3-4"}}}
            ct = _ct_context(sheets, [older, newer])
            bindings = bind([pkunit_operation()], ct=ct)
        self.assertEqual(bindings["$PKUNIT"]["values"], ["mg", "g", "kg"])

    def test_conflicting_codelist_codes_select_nothing(self):
        with tempfile.TemporaryDirectory() as temporary:
            reference = write_ct(temporary, "sdtmct-2025-03-28", [
                ("C85494", "PKUNIT", ["mg"]),
            ])
            sheets = library_sheet("2025-03-28")
            ct = _ct_context(sheets, [reference])
            operation = pkunit_operation(ct_conditions=[
                {"Codelist Code": "C85494"}, {"Codelist Code": "C66734"},
            ])
            bindings = bind([operation], ct=ct)
        # AND semantics: no codelist carries both codes, so the computed
        # list is empty — an empty membership, never an abstention.
        self.assertEqual(bindings["$PKUNIT"], {"kind": "list", "values": []})

    def test_unknown_codelist_code_selects_nothing(self):
        with tempfile.TemporaryDirectory() as temporary:
            reference = write_ct(temporary, "sdtmct-2025-03-28", [
                ("C85494", "PKUNIT", ["mg"]),
            ])
            sheets = library_sheet("2025-03-28")
            ct = _ct_context(sheets, [reference])
            operation = pkunit_operation(ct_conditions=[{"Codelist Code": "C99999"}])
            bindings = bind([operation], ct=ct)
        self.assertEqual(bindings["$PKUNIT"], {"kind": "list", "values": []})

    def test_null_condition_value_never_matches(self):
        with tempfile.TemporaryDirectory() as temporary:
            reference = write_ct(temporary, "sdtmct-2025-03-28", [
                ("C85494", "PKUNIT", ["mg"]),
            ])
            sheets = library_sheet("2025-03-28")
            ct = _ct_context(sheets, [reference])
            operation = pkunit_operation(ct_conditions=[{"Codelist Code": None}])
            bindings = bind([operation], ct=ct)
        self.assertEqual(bindings["$PKUNIT"], {"kind": "list", "values": []})

    def test_missing_selected_package_body_abstains(self):
        with tempfile.TemporaryDirectory() as temporary:
            reference = write_ct(temporary, "sdtmct-2024-09-27", [
                ("C85494", "PKUNIT", ["mg"]),
            ])
            # The Library sheet selects 2025-03-28 but only the 2024 body
            # loaded — the engine reports a missing reference, so the
            # independent evaluation cannot reconstruct anything.
            sheets = library_sheet("2025-03-28")
            ct = _ct_context(sheets, [reference])
            self.assertIsNone(bind([pkunit_operation()], ct=ct))

    def test_row_keyed_version_abstains(self):
        with tempfile.TemporaryDirectory() as temporary:
            reference = write_ct(temporary, "sdtmct-2025-03-28", [
                ("C85494", "PKUNIT", ["mg"]),
            ])
            sheets = library_sheet("2025-03-28")
            ct = _ct_context(sheets, [reference])
            operation = pkunit_operation(version="TSVCDVER")
            self.assertIsNone(bind([operation], ct=ct))

    def test_fixed_version_abstains(self):
        with tempfile.TemporaryDirectory() as temporary:
            reference = write_ct(temporary, "sdtmct-2025-03-28", [
                ("C85494", "PKUNIT", ["mg"]),
            ])
            sheets = library_sheet("2025-03-28")
            ct = _ct_context(sheets, [reference])
            self.assertIsNone(bind([pkunit_operation(version="2025-03-28")], ct=ct))
            self.assertIsNone(bind([pkunit_operation(ct_version="2025-03-28")], ct=ct))

    def test_explicit_ct_packages_abstain(self):
        with tempfile.TemporaryDirectory() as temporary:
            reference = write_ct(temporary, "sdtmct-2025-03-28", [
                ("C85494", "PKUNIT", ["mg"]),
            ])
            sheets = library_sheet("2025-03-28")
            ct = _ct_context(sheets, [reference])
            operation = pkunit_operation(ct_packages=["sdtmct-2025-03-28"])
            self.assertIsNone(bind([operation], ct=ct))

    def test_term_codes_codelist_codes_and_condition_keys_bind(self):
        with tempfile.TemporaryDirectory() as temporary:
            reference = write_ct(temporary, "sdtmct-2025-03-28", [
                ("C85494", "PKUNIT", ["mg"]),
            ])
            sheets = library_sheet("2025-03-28")
            ct = _ct_context(sheets, [reference])
            self.assertEqual(
                bind([pkunit_operation(ct_attribute="Term CCODE")], ct=ct)["$PKUNIT"],
                {"kind": "list", "values": ["C1"]})
            self.assertEqual(
                bind([pkunit_operation(ct_attribute="Codelist Code")], ct=ct)["$PKUNIT"],
                {"kind": "list", "values": ["C85494"]})
            self.assertEqual(bind(
                [pkunit_operation(ct_conditions=[{"Extensible": "Yes"}])], ct=ct)["$PKUNIT"],
                {"kind": "list", "values": ["mg"]})
            self.assertEqual(bind(
                [pkunit_operation(ct_conditions=[{"Standard Type": "SDTM"}])], ct=ct)["$PKUNIT"],
                {"kind": "list", "values": ["mg"]})

    def test_unreadable_or_missing_body_abstains(self):
        with tempfile.TemporaryDirectory() as temporary:
            broken = Path(temporary) / "sdtmct-2025-03-28.json"
            broken.write_text("{not json")
            sheets = library_sheet("2025-03-28")
            ct = _ct_context(sheets, [{"id": "sdtmct-2025-03-28", "files": [str(broken)]}])
            self.assertIsNone(bind([pkunit_operation()], ct=ct))
            missing = _ct_context(sheets, [{"id": "sdtmct-2025-03-28", "files": ["/nonexistent.json"]}])
            self.assertIsNone(bind([pkunit_operation()], ct=missing))

    def test_no_ct_context_abstains_like_the_joined_path(self):
        # `published_join_expectation` binds operations without CT
        # evidence; a CT read must keep abstaining there exactly as
        # before this support existed.
        self.assertIsNone(bind([pkunit_operation()]))
        self.assertIsNone(bind([pkunit_operation()], ct=None))

    def test_no_ct_packages_at_all_abstains(self):
        sheets = {"Library": {1: {"A": "Product", "B": "Version"}, 2: {"A": "sdtmig", "B": "3-4"}}}
        ct = _ct_context(sheets, [])
        self.assertIsNone(bind([pkunit_operation()], ct=ct))

    def test_dot_form_library_version_selects_the_dashed_package(self):
        with tempfile.TemporaryDirectory() as temporary:
            reference = write_ct(temporary, "sdtmct-2025-03-28", [
                ("C85494", "PKUNIT", ["mg"]),
            ])
            rows = {
                1: {"A": "Product", "B": "Version"},
                2: {"A": "sdtmig", "B": "3.4"},
                3: {"A": "sdtmct", "B": "2025.03.28"},
            }
            ct = _ct_context({"Library": rows}, [reference])
            bindings = bind([pkunit_operation()], ct=ct)
        self.assertEqual(bindings["$PKUNIT"]["values"], ["mg"])


def pp_sheets(data_rows, library=None):
    """Workbook-shaped sheets for a one-table PP submission.

    `data_rows` maps sheet row numbers (5 and up) to `(PPTESTCD, PPTEST,
    PPORRESU)` triples.
    """
    sheets = {
        "Datasets": {
            1: {"A": "Filename", "B": "Label"},
            2: {"A": "pp.xpt", "B": "Pharmacokinetics Parameters"},
        },
        "pp.xpt": {
            1: {"A": "PPTESTCD", "B": "PPTEST", "C": "PPORRESU"},
            2: {"A": "Parameter Short Name", "B": "Parameter Name", "C": "Original Units"},
            3: {"A": "Char", "B": "Char", "C": "Char"},
            4: {"A": "50", "B": "50", "C": "50"},
        },
    }
    if library is not None:
        sheets["Library"] = library["Library"]
    for number, (testcd, test, unit) in data_rows.items():
        sheets["pp.xpt"][number] = {"A": testcd, "B": test, "C": unit}
    return sheets


def pkunit_rule(check=None):
    return {
        "Rule Type": "Record Data",
        "Sensitivity": "Record",
        "Scope": {"Classes": {"Include": ["FINDINGS"]}, "Domains": {"Include": ["PP"]}},
        "Check": check or {"all": [
            {"name": "PPTEST", "operator": "not_matches_regex", "value": "(?i)norm|by"},
            {"name": "PPORRESU", "operator": "is_not_contained_by", "value": "$PKUNIT"},
        ]},
        "Operations": [pkunit_operation()],
        "Outcome": {"Output Variables": ["PPORRESU", "PPTEST", "PPTESTCD"]},
    }


def validation_rows(rows):
    """Validation annotations: `rows` as `{sheet row: {variable: value}}`."""
    validation = {
        1: dict(zip("ABCDEF", ("Error group", "Sheet", "Error level", "Row num", "Variable", "Error value"))),
    }
    index = 2
    for sheet_row, variables in sorted(rows.items()):
        for variable, value in variables.items():
            validation[index] = dict(zip(
                "ABCDEF", (1, "pp.xpt", "Record", Decimal(sheet_row), variable, value)))
            index += 1
    return validation


class CodelistAttributeOrthogonalTests(unittest.TestCase):
    """The independent Record expectation over CT term membership."""

    def evaluate(self, data_rows, annotated, ct_codelists=None, rule=None):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        codelists = ct_codelists if ct_codelists is not None else [
            ("C85494", "PKUNIT", ["mg", "g", "kg"]),
        ]
        reference = write_ct(temporary.name, "sdtmct-2025-03-28", codelists)
        library = library_sheet("2025-03-28")
        sheets = pp_sheets(data_rows, library)
        validation = validation_rows(annotated)
        return orthogonal_record_expectation(
            rule or pkunit_rule(), sheets, validation,
            {"pp.xpt": sorted(data_rows)}, {"pp.xpt": {"file": "pp.xpt", "domain": "PP"}},
            ["pp.xpt"], references=[reference],
        )

    def test_derives_failing_rows_and_typed_outputs(self):
        expectation = self.evaluate(
            {5: ("AUCIFP", "AUC Infinity Pred", "day*ug/mL/mg"), 6: ("CLEAR", "Clearance", "mg")},
            {5: {"PPORRESU": "day*ug/mL/mg", "PPTESTCD": "AUCIFP", "PPTEST": "AUC Infinity Pred"}},
        )
        self.assertEqual(expectation, ({"pp.xpt": [
            {"row_number": 1, "values": {
                "PPORRESU": "day*ug/mL/mg", "PPTEST": "AUC Infinity Pred", "PPTESTCD": "AUCIFP"}},
        ]}, {"pp.xpt": "fail"}))

    def test_empty_and_missing_cells_fail_negative_membership(self):
        # A blank unit is not a member: the negative whole-cell leaf
        # fails it exactly like an unlisted value.
        expectation = self.evaluate(
            {5: ("CLEAR", "Clearance", ""), 6: ("AUCIFP", "AUC Infinity Pred", "mg")},
            {5: {"PPORRESU": "", "PPTESTCD": "CLEAR", "PPTEST": "Clearance"}},
        )
        self.assertEqual(expectation, ({"pp.xpt": [
            {"row_number": 1, "values": {"PPORRESU": "", "PPTEST": "Clearance", "PPTESTCD": "CLEAR"}},
        ]}, {"pp.xpt": "fail"}))

    def test_membership_is_case_sensitive(self):
        # "MG" is not "mg": byte-exact whole-cell membership.
        expectation = self.evaluate(
            {5: ("CLEAR", "Clearance", "MG")},
            {5: {"PPORRESU": "MG", "PPTESTCD": "CLEAR", "PPTEST": "Clearance"}},
        )
        self.assertEqual(expectation, ({"pp.xpt": [
            {"row_number": 1, "values": {"PPORRESU": "MG", "PPTEST": "Clearance", "PPTESTCD": "CLEAR"}},
        ]}, {"pp.xpt": "fail"}))

    def test_regex_guard_excludes_normalized_rows(self):
        # "AUC Infinity Pred Norm by Dose" matches `(?i)norm|by`, so the
        # guard clears the row whatever its unit is.
        expectation = self.evaluate(
            {5: ("AUCIFP", "AUC Infinity Pred Norm by Dose", "furlong"),
             6: ("CLEAR", "Clearance", "furlong")},
            {6: {"PPORRESU": "furlong", "PPTESTCD": "CLEAR", "PPTEST": "Clearance"}},
        )
        self.assertEqual(expectation, ({"pp.xpt": [
            {"row_number": 2, "values": {"PPORRESU": "furlong", "PPTEST": "Clearance", "PPTESTCD": "CLEAR"}},
        ]}, {"pp.xpt": "fail"}))

    def test_annotation_on_a_cleared_row_abstains(self):
        # The workbook annotates row 5, but the independent evaluation
        # clears it — conflicting evidence never produces an expectation.
        expectation = self.evaluate(
            {5: ("CLEAR", "Clearance", "mg"), 6: ("AUCIFP", "AUC Infinity Pred", "furlong")},
            {5: {"PPORRESU": "mg", "PPTESTCD": "CLEAR", "PPTEST": "Clearance"},
             6: {"PPORRESU": "furlong", "PPTESTCD": "AUCIFP", "PPTEST": "AUC Infinity Pred"}},
        )
        self.assertIsNone(expectation)

    def test_missing_annotation_for_a_failing_row_abstains(self):
        expectation = self.evaluate(
            {5: ("CLEAR", "Clearance", "furlong"), 6: ("AUCIFP", "AUC Infinity Pred", "league")},
            {5: {"PPORRESU": "furlong", "PPTESTCD": "CLEAR", "PPTEST": "Clearance"}},
        )
        self.assertIsNone(expectation)

    def test_wrong_annotated_value_abstains(self):
        expectation = self.evaluate(
            {5: ("CLEAR", "Clearance", "furlong")},
            {5: {"PPORRESU": "furlong", "PPTESTCD": "CLEAR", "PPTEST": "Wrong Name"}},
        )
        self.assertIsNone(expectation)

    def test_no_ct_evidence_abstains(self):
        sheets = pp_sheets({5: ("CLEAR", "Clearance", "furlong")}, library_sheet("2025-03-28"))
        validation = validation_rows({5: {"PPORRESU": "furlong", "PPTESTCD": "CLEAR", "PPTEST": "Clearance"}})
        expectation = orthogonal_record_expectation(
            pkunit_rule(), sheets, validation, {"pp.xpt": [5]},
            {"pp.xpt": {"file": "pp.xpt", "domain": "PP"}}, ["pp.xpt"],
        )
        self.assertIsNone(expectation)


class CodelistAttributeStrictTests(unittest.TestCase):
    """End-to-end strict comparison through `assess_strict`."""

    def fixture(self, unit="furlong"):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        reference = write_ct(temporary.name, "sdtmct-2025-03-28", [
            ("C85494", "PKUNIT", ["mg", "g", "kg"]),
        ])
        sheets = pp_sheets(
            {5: ("CLEAR", "Clearance", unit), 6: ("AUCIFP", "AUC Infinity Pred", "mg")},
            library_sheet("2025-03-28"),
        )
        validation = validation_rows(
            {5: {"PPORRESU": unit, "PPTESTCD": "CLEAR", "PPTEST": "Clearance"}})
        values = {"PPORRESU": unit, "PPTEST": "Clearance", "PPTESTCD": "CLEAR"}
        record = {
            "execution": "succeeded",
            "datasets": [{
                "file": "pp.xpt", "domain": "PP", "class": "FINDINGS",
                "derived_attributes": {},
            }],
            "references": [reference],
            "result": {
                "status": "accepted", "sensitivity": "record", "diagnostic": None,
                "reports": [{
                    "file_name": "pp.xpt", "status": "succeeded", "outcome": "fail",
                    "finding_count": 1, "diagnostic": None,
                    "findings": [{"row_number": 1, "values": dict(values)}],
                }],
            },
        }
        return record, sheets, validation, values

    def assess(self, record, sheets, validation):
        return assess_strict(
            record, "negative", pkunit_rule(), sheets,
            validation=validation, row_maps={"pp.xpt": [5, 6]},
        )

    def test_strict_matches_when_engine_output_agrees(self):
        record, sheets, validation, _ = self.fixture()
        outcome = self.assess(record, sheets, validation)
        self.assertEqual(outcome["status"], "matches")
        self.assertIn("record_locations_and_full_projection", outcome["checked"])

    def test_strict_differs_on_a_wrong_output_value(self):
        record, sheets, validation, _ = self.fixture()
        record["result"]["reports"][0]["findings"][0]["values"]["PPORRESU"] = "mg"
        self.assertEqual(self.assess(record, sheets, validation)["status"], "different")

    def test_strict_differs_on_a_missing_finding(self):
        record, sheets, validation, _ = self.fixture()
        record["result"]["reports"][0]["findings"] = []
        record["result"]["reports"][0]["finding_count"] = 0
        record["result"]["reports"][0]["outcome"] = "pass"
        self.assertEqual(self.assess(record, sheets, validation)["status"], "different")

    def test_strict_differs_on_an_extra_finding(self):
        record, sheets, validation, _ = self.fixture()
        findings = record["result"]["reports"][0]["findings"]
        findings.append({"row_number": 2, "values": {
            "PPORRESU": "mg", "PPTEST": "AUC Infinity Pred", "PPTESTCD": "AUCIFP"}})
        record["result"]["reports"][0]["finding_count"] = 2
        self.assertEqual(self.assess(record, sheets, validation)["status"], "different")

    def test_strict_pends_without_ct_evidence(self):
        record, sheets, validation, _ = self.fixture()
        record["references"] = []
        outcome = self.assess(record, sheets, validation)
        self.assertEqual(outcome["status"], "pending")

    def test_strict_pends_when_annotations_contradict_independent_rows(self):
        # The annotations accuse row 5 although its unit is a member:
        # the conflicting evidence keeps the case pending rather than
        # fabricating either expectation.
        record, sheets, validation, _ = self.fixture(unit="mg")
        outcome = self.assess(record, sheets, validation)
        self.assertEqual(outcome["status"], "pending")


if __name__ == "__main__":
    unittest.main()

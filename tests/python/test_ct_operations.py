"""The standalone CT package queries through the public Python
API: `Operations.get_codelist_attributes` over already-loaded
`CtMetadata` packages and `Operations.valid_codelist_dates` over
declared package ids — the same small fixtures as the Rust suite,
plus the signature-error boundaries."""

import json
import unittest

from core_rs import CtMetadata, DefineMetadata, Operations

SDTM_2024 = json.dumps(
    {
        "version": "2024-09-27",
        "codelists": [
            {
                "conceptId": "C85494",
                "submissionValue": "PKUNIT",
                "extensible": "true",
                "terms": [
                    {"conceptId": "C28253", "submissionValue": "mg"},
                    {"conceptId": "C48155", "submissionValue": "g"},
                ],
            },
            {
                "conceptId": "C11111",
                "submissionValue": "NOEXT",
                "terms": [{"conceptId": "C90001", "submissionValue": "X"}],
            },
        ],
    }
)

SDTM_2025 = json.dumps(
    {
        "version": "2025-03-28",
        "codelists": [
            {
                "conceptId": "C85494",
                "submissionValue": "PKUNIT",
                "extensible": "true",
                "terms": [
                    {"conceptId": "C28253", "submissionValue": "mg"},
                    {"conceptId": "C48155", "submissionValue": "g"},
                    {"conceptId": "C48570", "submissionValue": "kg"},
                ],
            },
            {
                "conceptId": "C33333",
                "submissionValue": "EMPTY",
                "extensible": "false",
                "terms": [],
            },
        ],
    }
)

ADAM = json.dumps(
    {
        "version": "2024-06-14",
        "codelists": [
            {
                "conceptId": "C44444",
                "submissionValue": "PARCAT",
                "extensible": "true",
                "terms": [{"conceptId": "C90003", "submissionValue": "A"}],
            }
        ],
    }
)


class CodelistAttributeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.sdtm_2024 = CtMetadata.from_json("sdtmct-2024-09-27", SDTM_2024)
        cls.sdtm_2025 = CtMetadata.from_json("sdtmct-2025-03-28", SDTM_2025)
        cls.adam = CtMetadata.from_json("adamct-2024-06-14", ADAM)

    def test_term_signification_dedups_across_versions(self):
        self.assertEqual(
            Operations.get_codelist_attributes(
                [self.sdtm_2024, self.sdtm_2025],
                ct_attribute="Term Signification",
                ct_conditions=[{"Codelist Code": "C85494"}],
            ),
            ["mg", "g", "kg"],
        )
        self.assertEqual(
            Operations.get_codelist_attributes(
                [self.sdtm_2024],
                ct_attribute="Term CCODE",
                ct_conditions=[{"Codelist Code": "C85494"}],
            ),
            ["C28253", "C48155"],
        )

    def test_codelist_code_and_extensible(self):
        # `Extensible: "No"` selects the declared `false` list —
        # including its empty-term list — never an absent flag.
        self.assertEqual(
            Operations.get_codelist_attributes(
                [self.sdtm_2025, self.sdtm_2024],
                ct_attribute="Codelist Code",
                ct_conditions=[{"Extensible": "No"}],
            ),
            ["C33333"],
        )
        # The explicit null selects only absent `extensible`.
        self.assertEqual(
            Operations.get_codelist_attributes(
                [self.sdtm_2025, self.sdtm_2024],
                ct_attribute="Codelist Code",
                ct_conditions=[{"Extensible": None}],
            ),
            ["C11111"],
        )
        # `Standard Type` folds ASCII case.
        self.assertEqual(
            Operations.get_codelist_attributes(
                [self.sdtm_2024, self.adam],
                ct_attribute="Codelist Code",
                ct_conditions=[{"Standard Type": "SDTM"}],
            ),
            ["C85494", "C11111"],
        )

    def test_null_and_conflicting_conditions_empty(self):
        self.assertEqual(
            Operations.get_codelist_attributes(
                [self.sdtm_2024],
                ct_attribute="Codelist Code",
                ct_conditions=[{"Codelist Code": None}],
            ),
            [],
        )
        self.assertEqual(
            Operations.get_codelist_attributes(
                [self.sdtm_2024],
                ct_attribute="Codelist Code",
                ct_conditions=[
                    {"Codelist Code": "C85494"},
                    {"Codelist Code": "C00000"},
                ],
            ),
            [],
        )
        # An explicitly empty package list is empty, never a fetch.
        self.assertEqual(
            Operations.get_codelist_attributes(
                [], ct_attribute="Codelist Code"
            ),
            [],
        )

    def test_signature_and_value_errors(self):
        with self.assertRaises(ValueError):
            Operations.get_codelist_attributes(
                [self.sdtm_2024], ct_attribute="Label"
            )
        with self.assertRaises(ValueError):
            Operations.get_codelist_attributes(
                [self.sdtm_2024],
                ct_attribute="Codelist Code",
                ct_conditions=[{"Extensible": "true"}],
            )
        with self.assertRaises(ValueError):
            Operations.get_codelist_attributes(
                [self.sdtm_2024],
                ct_attribute="Codelist Code",
                ct_conditions=[{"Bogus": "x"}],
            )
        with self.assertRaises(TypeError):
            Operations.get_codelist_attributes(
                ["sdtmct-2024-09-27"], ct_attribute="Codelist Code"
            )
        with self.assertRaises(TypeError):
            Operations.get_codelist_attributes(
                [self.sdtm_2024],
                ct_attribute="Codelist Code",
                ct_conditions=["Codelist Code"],
            )
        with self.assertRaises(TypeError):
            Operations.get_codelist_attributes(
                [self.sdtm_2024],
                ct_attribute="Codelist Code",
                ct_conditions=[{"Codelist Code": 3}],
            )


class ValidCodelistDatesTests(unittest.TestCase):
    IDS = [
        "sdtmct-2025-03-28",
        "adamct-2024-06-14",
        "sdtmct-2024-09-27",
        "cdashct-2025-03-28",
        # Only a parsed id — no package body is ever constructed.
        "sendct-2020-01-01",
    ]

    def test_default_standard_selects_family(self):
        self.assertEqual(
            Operations.valid_codelist_dates(self.IDS, standard="sdtmig"),
            ["2024-09-27", "2025-03-28"],
        )
        # The bare family name works too.
        self.assertEqual(
            Operations.valid_codelist_dates(self.IDS, standard="SDTM"),
            ["2024-09-27", "2025-03-28"],
        )

    def test_explicit_types_override(self):
        self.assertEqual(
            Operations.valid_codelist_dates(
                self.IDS, standard="sdtmig", ct_package_types=["SDTM", "ADAM"]
            ),
            ["2024-06-14", "2024-09-27", "2025-03-28"],
        )
        self.assertEqual(
            Operations.valid_codelist_dates(
                self.IDS, standard="sdtmig", ct_package_types=[]
            ),
            [],
        )

    def test_errors(self):
        with self.assertRaises(ValueError):
            Operations.valid_codelist_dates(self.IDS)
        with self.assertRaises(ValueError):
            Operations.valid_codelist_dates(["not-a-package-id"], standard="sdtmig")
        with self.assertRaises(TypeError):
            Operations.valid_codelist_dates("sdtmct-2025-03-28", standard="sdtmig")


# A Define-XML 2.1 fragment: `CL.NVTESTCD` (NCI alias `C22222`)
# carries `def:ExtendedValue` terms — `INTP` hits the CT list
# directly, `alias` hits a `;`-split synonym, `MISSINGX` matches
# nothing, and the unnamespaced decoy is ignored.
EXTENSION_DEFINE = """<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1">
<ItemGroupDef OID="IG.AE" Name="AE"><ItemRef ItemOID="IT.X" Mandatory="No" OrderNumber="1"/></ItemGroupDef>
<ItemDef OID="IT.X" Name="X"><CodeListRef CodeListOID="CL.NVTESTCD"/></ItemDef>
<CodeList OID="CL.NVTESTCD" Name="Nervous System Test Code">
  <CodeListItem CodedValue="INTP" def:ExtendedValue="Yes"/>
  <EnumeratedItem CodedValue="alias" def:ExtendedValue="Yes"/>
  <EnumeratedItem CodedValue="MISSINGX" def:ExtendedValue="Yes"/>
  <CodeListItem CodedValue="OTHER" ExtendedValue="Yes"/>
  <Alias Context="nci:ExtCodeID" Name="C22222"/>
</CodeList>
</MetaDataVersion></Study></ODM>
"""

EXTENSION_CT = json.dumps(
    {
        "version": "2024-09-27",
        "codelists": [
            {
                "conceptId": "C22222",
                "submissionValue": "NVTESTCD",
                "extensible": "false",
                "terms": [
                    {"conceptId": "C1", "submissionValue": "INTP"},
                    {
                        "conceptId": "C2",
                        "submissionValue": "ALPHA",
                        "synonyms": ["one ; alias"],
                    },
                ],
            }
        ],
    }
)


class DefineExtendedTermsInCtTest(unittest.TestCase):
    def setUp(self):
        self.define = DefineMetadata.from_xml(EXTENSION_DEFINE)
        self.package = CtMetadata.from_json("sdtmct-2024-09-27", EXTENSION_CT)

    def test_matched_and_unmatched_extensions(self):
        self.assertEqual(
            Operations.define_extended_terms_in_ct(
                self.define, [self.package]
            ),
            [
                "Nervous System Test Code (C22222): INTP",
                "Nervous System Test Code (C22222): alias",
            ],
        )

    def test_no_package_and_type_boundaries(self):
        self.assertEqual(
            Operations.define_extended_terms_in_ct(self.define, []), []
        )
        with self.assertRaises(TypeError):
            Operations.define_extended_terms_in_ct(
                "xml", [self.package]
            )
        with self.assertRaises(TypeError):
            Operations.define_extended_terms_in_ct(
                self.define, [self.package], case_sensitive="yes"
            )
        with self.assertRaises(TypeError):
            Operations.define_extended_terms_in_ct(
                self.define, "sdtmct-2024-09-27"
            )


FIXED_CT = json.dumps(
    {
        "version": "2024-09-27",
        "codelists": [
            {
                "conceptId": "C85494",
                "submissionValue": "PKUNIT",
                "extensible": "true",
                "terms": [
                    {"conceptId": "C28253", "submissionValue": "mg"},
                    {"conceptId": "C48155", "submissionValue": "g"},
                ],
            },
            {
                "conceptId": "C11111",
                "submissionValue": "NOEXT",
                "terms": [{"conceptId": "C90001", "submissionValue": "X"}],
            },
            {
                "conceptId": "C22222",
                "submissionValue": "EXFALSE",
                "extensible": "false",
                "terms": [],
            },
        ],
    }
)

COLLIDING_CT = json.dumps(
    {
        "version": "2024-09-27",
        "codelists": [
            {
                "conceptId": "C85494",
                "submissionValue": "PKUNIT",
                "extensible": "true",
                "terms": [],
            },
            {
                "conceptId": "C44444",
                "submissionValue": "pkunit",
                "extensible": "false",
                "terms": [],
            },
        ],
    }
)


class CodelistTermsTests(unittest.TestCase):
    """The standalone `codelist_terms`/`codelist_extensible` reads
    over one fixed package."""

    @classmethod
    def setUpClass(cls):
        cls.package = CtMetadata.from_json("sdtmct-2024-09-27", FIXED_CT)
        cls.colliding = CtMetadata.from_json("sdtmct-2024-09-27", COLLIDING_CT)

    def test_level_returntype_combinations(self):
        self.assertEqual(
            Operations.codelist_terms(
                self.package, codelists=["PKUNIT"], level="term", returntype="value"
            ),
            ["mg", "g"],
        )
        self.assertEqual(
            Operations.codelist_terms(
                self.package, codelists=["PKUNIT"], level="term", returntype="code"
            ),
            ["C28253", "C48155"],
        )
        # The codelist level emits one value per list — empty-term
        # lists included.
        self.assertEqual(
            Operations.codelist_terms(
                self.package,
                codelists=["PKUNIT", "EXFALSE"],
                level="codelist",
                returntype="value",
            ),
            ["PKUNIT", "EXFALSE"],
        )
        self.assertEqual(
            Operations.codelist_terms(
                self.package, codelists=["EXFALSE"], level="codelist", returntype="code"
            ),
            ["C22222"],
        )

    def test_order_duplicates_case_and_empty_results(self):
        # Request order decides; repeated requests repeat the list;
        # name matching folds ASCII case.
        self.assertEqual(
            Operations.codelist_terms(
                self.package,
                codelists=["NOEXT", "pkunit", "PKUNIT"],
                level="term",
                returntype="value",
            ),
            ["X", "mg", "g", "mg", "g"],
        )
        # An empty-term list at the term level is an empty result.
        self.assertEqual(
            Operations.codelist_terms(
                self.package, codelists=["EXFALSE"], level="term", returntype="value"
            ),
            [],
        )

    def test_errors(self):
        with self.assertRaises(ValueError):
            Operations.codelist_terms(
                self.package, codelists=[], level="term", returntype="value"
            )
        with self.assertRaises(ValueError):
            Operations.codelist_terms(
                self.package, codelists=["NOSUCH"], level="term", returntype="value"
            )
        with self.assertRaises(ValueError):
            Operations.codelist_terms(
                self.package, codelists=["PKUNIT"], level="Term", returntype="value"
            )
        with self.assertRaises(ValueError):
            Operations.codelist_terms(
                self.package, codelists=["PKUNIT"], level="term", returntype="decode"
            )
        # The case-colliding pair is ambiguous under the insensitive
        # comparison.
        with self.assertRaises(ValueError):
            Operations.codelist_terms(
                self.colliding, codelists=["PKUNIT"], level="term", returntype="value"
            )
        with self.assertRaises(TypeError):
            Operations.codelist_terms(
                "sdtmct-2024-09-27", codelists=["PKUNIT"], level="term", returntype="value"
            )
        with self.assertRaises(TypeError):
            Operations.codelist_terms(
                self.package, codelists="PKUNIT", level="term", returntype="value"
            )

    def test_extensible(self):
        self.assertIs(
            Operations.codelist_extensible(self.package, codelist="PKUNIT"), True
        )
        self.assertIs(
            Operations.codelist_extensible(self.package, codelist="EXFALSE"), False
        )
        # An absent `extensible` attribute is `None` — not `False`.
        self.assertIsNone(
            Operations.codelist_extensible(self.package, codelist="NOEXT")
        )
        # The exact comparison does not fold case.
        with self.assertRaises(ValueError):
            Operations.codelist_extensible(self.package, codelist="pkunit")
        with self.assertRaises(ValueError):
            Operations.codelist_extensible(self.package, codelist="NOSUCH")
        # The case-distinct pair resolves each spelling exactly.
        self.assertIs(
            Operations.codelist_extensible(self.colliding, codelist="PKUNIT"), True
        )
        self.assertIs(
            Operations.codelist_extensible(self.colliding, codelist="pkunit"), False
        )
        with self.assertRaises(TypeError):
            Operations.codelist_extensible("sdtmct-2024-09-27", codelist="PKUNIT")
        with self.assertRaises(TypeError):
            Operations.codelist_extensible(self.package, codelist=5)


if __name__ == "__main__":
    unittest.main()


class DefineExtensibleCodelistsTest(unittest.TestCase):
    def setUp(self):
        self.define = DefineMetadata.from_xml(EXTENSION_DEFINE)

    def test_all_and_case_folded_named_lookup_without_ct(self):
        expected = ["INTP", "alias", "MISSINGX"]
        self.assertEqual(
            Operations.define_extensible_codelists(self.define, codelists=["ALL"]),
            expected,
        )
        self.assertEqual(
            Operations.define_extensible_codelists(
                self.define, codelists=["nervous system test code"]
            ),
            expected,
        )

    def test_errors(self):
        for codelists in ([], ["ALL", "Nervous System Test Code"], ["No such list"]):
            with self.subTest(codelists=codelists), self.assertRaises(ValueError):
                Operations.define_extensible_codelists(self.define, codelists=codelists)
        with self.assertRaises(TypeError):
            Operations.define_extensible_codelists("xml", codelists=["ALL"])
        with self.assertRaises(TypeError):
            Operations.define_extensible_codelists(self.define, codelists="ALL")

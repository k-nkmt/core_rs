"""CDISC Library and Controlled Terminology metadata loading through
the public Python API: `LibraryMetadata.from_json` / `CtMetadata.from_json`
construction over service-shaped JSON, normalized lookups, optional model
identity, and `ValueError` rejection for malformed or mismatched input."""

import json
import unittest

from core_rs import CtMetadata, LibraryMetadata

IG_JSON = json.dumps(
    {
        "version": "3.4",
        "_links": {
            "self": {"href": "/mdr/sdtmig/3-4"},
            "model": {"href": "/mdr/sdtm/2-0"},
        },
        "classes": [
            {
                "name": "Special-Purpose",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "DM",
                        "ordinal": "1",
                        "label": "Demographics",
                        "datasetVariables": [
                            {
                                "name": "SEX",
                                "ordinal": "2",
                                "simpleDatatype": "Char",
                                "label": "Sex",
                                "role": "Record Qualifier",
                                "core": "Req",
                                "_links": {
                                    "codelist": [
                                        {
                                            "href": "/mdr/ct/packages/"
                                            "sdtmct-2025-03-28/codelists/C66731"
                                        }
                                    ]
                                },
                            },
                            {"name": "USUBJID", "ordinal": "1"},
                            {"name": "RACE", "ordinal": "2"},
                        ],
                    }
                ],
            }
        ],
    }
)

MODEL_JSON = json.dumps(
    {
        "version": "2.0",
        "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
        "classes": [
            {
                "name": "Special-Purpose",
                "ordinal": "1",
                "classVariables": [{"name": "--SEQ", "ordinal": "1"}],
            }
        ],
    }
)

CT_JSON = json.dumps(
    {
        "version": "2025-03-28",
        "_links": {"self": {"href": "/mdr/ct/packages/sdtmct-2025-03-28"}},
        "codelists": [
            {
                "conceptId": "C66731",
                "submissionValue": "SEX",
                "name": "Sex",
                "extensible": "false",
                "terms": [
                    {
                        "conceptId": "C16576",
                        "submissionValue": "M",
                        "synonyms": ["Male"],
                    }
                ],
            },
            {"conceptId": "COTHER", "submissionValue": "OTHER", "extensible": "true"},
        ],
    }
)


class LibraryMetadataTests(unittest.TestCase):
    def test_variable_lookup(self):
        metadata = LibraryMetadata.from_json("sdtmig", "3.4", IG_JSON)
        self.assertEqual(metadata.product, "sdtmig")
        self.assertEqual(metadata.version, "3.4")
        self.assertIsNone(metadata.model_version)

        variable = metadata.variable("dm", "SEX")
        self.assertEqual(
            variable,
            {
                "name": "SEX",
                "ordinal": 2,
                "label": "Sex",
                "data_type": "Char",
                "role": "Record Qualifier",
                "core": "Req",
                "codelist_codes": ["C66731"],
            },
        )
        # Domain names match case-insensitively; variable names are exact.
        self.assertIsNone(metadata.variable("DM", "sex"))
        self.assertIsNone(metadata.variable("AE", "SEX"))
        self.assertIsNone(metadata.variable("DM", "BMI"))

        usubjid = metadata.variable("DM", "USUBJID")
        self.assertEqual(usubjid["ordinal"], 1)
        self.assertEqual(usubjid["codelist_codes"], [])
        self.assertIsNone(usubjid["core"])

    def test_model_version_optional(self):
        metadata = LibraryMetadata.from_json(
            "sdtmig", "3-4", IG_JSON, model_json=MODEL_JSON
        )
        self.assertEqual(metadata.model_version, "2.0")
        # The model link alone does not create a model.
        alone = LibraryMetadata.from_json("sdtmig", "3.4", IG_JSON)
        self.assertIsNone(alone.model_version)

    def test_invalid_input_raises_value_error(self):
        with self.assertRaises(ValueError):
            LibraryMetadata.from_json("sdtmig", "3.5", IG_JSON)
        with self.assertRaises(ValueError):
            LibraryMetadata.from_json("sdtmig", "3.4", "{")
        with self.assertRaises(ValueError):
            LibraryMetadata.from_json("sdtmig", "3.4", IG_JSON, model_json="{}")
        with self.assertRaises(ValueError):
            LibraryMetadata.from_json(
                "sdtmig", "3.4", '{"version": "3.4", "classes": []}', model_json=MODEL_JSON
            )

    def test_from_json_rejects_wrong_argument_types(self):
        with self.assertRaises((TypeError, ValueError)):
            LibraryMetadata.from_json("sdtmig", "3.4", 5)


class CtMetadataTests(unittest.TestCase):
    def test_codelist_and_term_lookups(self):
        metadata = CtMetadata.from_json("sdtmct-2025-03-28", CT_JSON)
        self.assertEqual(metadata.package_id, "sdtmct-2025-03-28")
        self.assertEqual(metadata.standard_type, "sdtm")
        self.assertEqual(metadata.date, "2025-03-28")

        codelist = metadata.codelist("C66731")
        self.assertEqual(
            codelist,
            {
                "concept_id": "C66731",
                "submission_value": "SEX",
                "name": "Sex",
                "extensible": False,
                "synonyms": [],
            },
        )
        self.assertIsNone(metadata.codelist("C00000"))

        term = metadata.term("C66731", "M")
        self.assertEqual(
            term,
            {"concept_id": "C16576", "submission_value": "M", "synonyms": ["Male"]},
        )
        self.assertIsNone(metadata.term("C66731", "m"))
        self.assertIsNone(metadata.term("C00000", "M"))

        other = metadata.codelist("COTHER")
        self.assertEqual(other["extensible"], True)
        self.assertIsNone(other["name"])

    def test_invalid_input_raises_value_error(self):
        with self.assertRaises(ValueError):
            CtMetadata.from_json("sdtmct-2025-02-30", CT_JSON)
        with self.assertRaises(ValueError):
            CtMetadata.from_json("sdtmct-2025-03-28", "{")
        with self.assertRaises(ValueError):
            CtMetadata.from_json(
                "sdtmct-2025-03-28", CT_JSON.replace("2025-03-28", "2025-03-27", 1)
            )
        with self.assertRaises(ValueError):
            CtMetadata.from_json(
                "sdtmct-2025-03-28",
                json.dumps(
                    {
                        "codelists": [
                            {"conceptId": "C1", "submissionValue": "A"},
                            {"conceptId": "C1", "submissionValue": "B"},
                        ]
                    }
                ),
            )


if __name__ == "__main__":
    unittest.main()

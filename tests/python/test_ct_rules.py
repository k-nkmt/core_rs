"""Rule-bound CT list queries through the public Python API —
the CORE-900003 `get_codelist_attributes` shape and the
CORE-900001 `valid_codelist_dates` shape, each in YAML and
programmatic parity on the same small fixtures."""

import json
import unittest

import pyarrow as pa
from core_rs import (
    BooleanLogic,
    CtMetadata,
    DefineMetadata,
    Operator,
    ReferenceData,
    Rule,
    evaluate_rule,
)
from core_rs import operations as ops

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
            }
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
            }
        ],
    }
)

PKUNIT_RULE = """\
Core: {Id: CT-2042, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Check:
  all:
    - name: PPTEST
      operator: not_matches_regex
      value: (?i)norm|by
    - name: PPORRESU
      operator: is_not_contained_by
      value: $PKUNIT
Operations:
  - ct_attribute: Term Signification
    id: $PKUNIT
    operator: get_codelist_attributes
    name: PKUNIT
    ct_conditions:
      - Codelist Code: C85494
Outcome:
  Message: not a PKUNIT
  Output Variables: [PPORRESU, PPTEST]
Rule Type: Record Data
Scope:
  Classes: {Include: [FINDINGS]}
  Domains: {Include: [PP]}
Sensitivity: Record
"""

DATES_RULE = """\
Core: {Id: CT-761, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Check:
  all:
    - any:
        - name: TSVCDREF
          operator: equal_to
          value: CDISC
          value_is_literal: true
        - name: TSVCDREF
          operator: equal_to
          value: CDISC CT
          value_is_literal: true
    - name: TSVCDVER
      operator: is_not_contained_by
      value: $valid_dates
Operations:
  - ct_package_types: [SDTM]
    id: $valid_dates
    operator: valid_codelist_dates
Outcome:
  Message: not a published date
  Output Variables: [TSVCDVER, TSVCDREF]
Rule Type: Record Data
Scope:
  Classes: {Include: [TRIAL DESIGN]}
  Domains: {Include: [TS]}
Sensitivity: Record
"""


def _table(domain, dataset_class, columns):
    """A one-batch table carrying the `domain`/`dataset_class`
    schema metadata the scope reads."""
    schema = pa.schema(
        {name: pa.string() for name in columns},
        metadata={
            b"domain": domain.encode(),
            b"dataset_class": dataset_class.encode(),
        },
    )
    return pa.Table.from_arrays(
        [pa.array(values, type=pa.string()) for values in columns.values()],
        schema=schema,
    )


def _pp(rows):
    return _table(
        "PP",
        "FINDINGS",
        {
            "PPTEST": [test for test, _ in rows],
            "PPORRESU": [unit for _, unit in rows],
        },
    )


def _ts(rows):
    return _table(
        "TS",
        "TRIAL DESIGN",
        {
            "TSVCDREF": [ref for ref, _ in rows],
            "TSVCDVER": [ver for _, ver in rows],
        },
    )


class CodelistAttributeRuleTests(unittest.TestCase):
    """The reduced CORE-900003 shape: `PPORRESU
    is_not_contained_by $PKUNIT` over the `C85494` `Term
    Signification` read for non-normalized parameters."""

    @classmethod
    def setUpClass(cls):
        cls.sdtm_2024 = CtMetadata.from_json("sdtmct-2024-09-27", SDTM_2024)
        cls.sdtm_2025 = CtMetadata.from_json("sdtmct-2025-03-28", SDTM_2025)

    def _references(self, **kwargs):
        return ReferenceData(
            ct_packages=[self.sdtm_2024, self.sdtm_2025], **kwargs
        )

    def test_yaml_rule_merges_loaded_bodies(self):
        result = evaluate_rule(
            PKUNIT_RULE,
            [_pp(
                [
                    ("Clearance", "furlong"),  # unlisted unit: fail
                    ("normalized", "furlong"),  # normalized: pass
                    ("Clearance", "mg"),  # listed in both: pass
                    ("Clearance", "kg"),  # listed in 2025 only: pass
                ]
            )],
            references=self._references(),
        )
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(
            finding.values,
            {"PPORRESU": "furlong", "PPTEST": "Clearance"},
        )

    def test_programmatic_rule_matches_yaml(self):
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.not_matches_regex("PPTEST", "(?i)norm|by"),
                    Operator.is_not_contained_by("PPORRESU", set_id="$PKUNIT"),
                ]
            ),
            message="not a PKUNIT",
            sensitivity="record",
            rule_id="CT-2042",
            output_variables=["PPORRESU", "PPTEST"],
            operations=[
                ops.get_codelist_attributes(
                    "$PKUNIT",
                    ct_attribute="Term Signification",
                    ct_conditions=[{"Codelist Code": "C85494"}],
                )
            ],
        )
        table = _pp([("Clearance", "furlong"), ("Clearance", "kg")])
        self.assertEqual(
            rule.evaluate([table], references=self._references()).to_dict(),
            evaluate_rule(
                PKUNIT_RULE, [table], references=self._references()
            ).to_dict(),
        )

    def test_selected_packages_override_declared_selection(self):
        # The runtime's selected ids choose the old package —
        # "kg" is unlisted there.
        result = evaluate_rule(
            PKUNIT_RULE,
            [_pp([("Clearance", "kg")])],
            references=self._references(
                selected_ct_packages=["sdtmct-2024-09-27"]
            ),
        )
        (report,) = result.reports
        self.assertEqual(report.outcome, "fail")

    def test_missing_package_body_is_incomplete(self):
        # The declared id resolves against bodies, not the catalog —
        # selecting `sdtmct-2024-09-27` while only the 2025 body is
        # loaded reports `missing_reference` before any table read.
        result = evaluate_rule(
            PKUNIT_RULE,
            [_pp([("Clearance", "mg")])],
            references=ReferenceData(
                ct_packages=[self.sdtm_2025],
                ct_catalog=["sdtmct-2024-09-27"],
                selected_ct_packages=["sdtmct-2024-09-27"],
            ),
        )
        (report,) = result.reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_reference")


class ValidDatesRuleTests(unittest.TestCase):
    """The reduced CORE-900001 shape: `TSVCDVER
    is_not_contained_by $valid_dates` for CDISC references — the
    catalog alone supplies the published-date list."""

    @classmethod
    def setUpClass(cls):
        cls.references = ReferenceData(
            ct_catalog=[
                "sdtmct-2024-09-27",
                "sdtmct-2025-03-28",
                "adamct-2024-06-14",
            ]
        )

    def test_yaml_rule_checks_the_catalog(self):
        result = evaluate_rule(
            DATES_RULE,
            [_ts(
                [
                    ("CDISC", "2025-03-28"),  # published SDTM: pass
                    ("CDISC", "2024-06-14"),  # an ADaM-only date: fail
                    ("OTHER", "1999-01-01"),  # non-CDISC ref: pass
                ]
            )],
            references=self.references,
        )
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(
            finding.values,
            {"TSVCDVER": "2024-06-14", "TSVCDREF": "CDISC"},
        )

    def test_programmatic_rule_matches_yaml(self):
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    BooleanLogic.any(
                        [
                            Operator.equal_to(
                                "TSVCDREF", value=pa.scalar("CDISC")
                            ),
                            Operator.equal_to(
                                "TSVCDREF", value=pa.scalar("CDISC CT")
                            ),
                        ]
                    ),
                    Operator.is_not_contained_by(
                        "TSVCDVER", set_id="$valid_dates"
                    ),
                ]
            ),
            message="not a published date",
            sensitivity="record",
            rule_id="CT-761",
            output_variables=["TSVCDVER", "TSVCDREF"],
            operations=[
                ops.valid_codelist_dates(
                    "$valid_dates", ct_package_types=["SDTM"]
                )
            ],
        )
        table = _ts([("CDISC", "2024-09-27"), ("CDISC", "1999-01-01")])
        self.assertEqual(
            rule.evaluate([table], references=self.references).to_dict(),
            evaluate_rule(
                DATES_RULE, [table], references=self.references
            ).to_dict(),
        )

    def test_missing_catalog_is_incomplete(self):
        result = evaluate_rule(DATES_RULE, [_ts([("CDISC", "2025-03-28")])])
        (report,) = result.reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "missing_reference")


if __name__ == "__main__":
    unittest.main()

SDTM_2024_CODES = json.dumps(
    {
        "version": "2024-09-27",
        "codelists": [
            {
                "conceptId": "C85494",
                "submissionValue": "TERM",
                "extensible": "true",
                "terms": [
                    {"conceptId": "C24A", "submissionValue": "old"},
                    {"conceptId": "CSHARED", "submissionValue": "shared"},
                ],
            }
        ],
    }
)

SDTM_2025_CODES = json.dumps(
    {
        "version": "2025-03-28",
        "codelists": [
            {
                "conceptId": "C85494",
                "submissionValue": "TERM",
                "extensible": "true",
                "terms": [
                    {"conceptId": "C25A", "submissionValue": "new"},
                    {"conceptId": "CSHARED", "submissionValue": "shared"},
                ],
            }
        ],
    }
)

VERSIONED_TERMS_RULE = """\
Core: {Id: CT-1080, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Check:
  all:
    - any:
        - name: TSVCDREF
          operator: equal_to
          value: CDISC
          value_is_literal: true
        - name: TSVCDREF
          operator: equal_to
          value: CDISC CT
          value_is_literal: true
    - name: $VALID_TERM_CODES
      operator: non_empty
    - name: TSVALCD
      operator: is_not_contained_by
      value: $VALID_TERM_CODES
Operations:
  - ct_attribute: Term CCODE
    id: $VALID_TERM_CODES
    name: TSVCDREF
    operator: get_codelist_attributes
    version: TSVCDVER
    ct_conditions:
      - Codelist Code: C85494
Outcome:
  Message: not a published term
  Output Variables: [TSVCDREF, TSVCDVER, TSVALCD]
Rule Type: Record Data
Scope:
  Classes: {Include: [TRIAL DESIGN]}
  Domains: {Include: [TS]}
Sensitivity: Record
"""


def _ts_codes(rows):
    return _table(
        "TS",
        "TRIAL DESIGN",
        {
            "TSVCDREF": [ref for ref, _, _ in rows],
            "TSVCDVER": [ver for _, ver, _ in rows],
            "TSVALCD": [code for _, _, code in rows],
        },
    )


class VersionedTermsRuleTests(unittest.TestCase):
    """The reduced CORE-900002 shape: `version: TSVCDVER` resolves
    each row's `Term CCODE` list from its own version cell, with an
    explicit selection as the null/empty/unregistered fallback."""

    @classmethod
    def setUpClass(cls):
        cls.sdtm_2024 = CtMetadata.from_json(
            "sdtmct-2024-09-27", SDTM_2024_CODES
        )
        cls.sdtm_2025 = CtMetadata.from_json(
            "sdtmct-2025-03-28", SDTM_2025_CODES
        )
        cls.table = _ts_codes(
            [
                ("CDISC", "2025-03-28", "C25A"),  # listed: pass
                ("CDISC", "2024-09-27", "C25A"),  # old list: fail
                ("CDISC", "1999-01-01", "C24A"),  # unregistered: pass
                ("CDISC", None, "C25A"),  # fallback row
            ]
        )

    def test_yaml_rule_resolves_each_rows_version(self):
        result = evaluate_rule(
            VERSIONED_TERMS_RULE,
            [self.table],
            references=ReferenceData(
                ct_packages=[self.sdtm_2024, self.sdtm_2025]
            ),
        )
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(
            finding.values,
            {"TSVCDREF": "CDISC", "TSVCDVER": "2024-09-27", "TSVALCD": "C25A"},
        )

    def test_programmatic_row_keyed_rule_matches_yaml(self):
        operation = ops.row_codelist_attributes(
            "$VALID_TERM_CODES",
            ct_attribute="Term CCODE",
            ct_conditions=[{"Codelist Code": "C85494"}],
            version_column="TSVCDVER",
        )
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    BooleanLogic.any(
                        [
                            Operator.equal_to("TSVCDREF", value=pa.scalar("CDISC")),
                            Operator.equal_to(
                                "TSVCDREF", value=pa.scalar("CDISC CT")
                            ),
                        ]
                    ),
                    Operator.non_empty(operation),
                    Operator.is_not_contained_by("TSVALCD", set_id=operation),
                ]
            ),
            message="not a published term",
            sensitivity="record",
            rule_id="CT-1080",
            output_variables=["TSVCDREF", "TSVCDVER", "TSVALCD"],
            operations=[operation],
        )
        references = ReferenceData(ct_packages=[self.sdtm_2024, self.sdtm_2025])
        self.assertEqual(
            rule.evaluate([self.table], references=references).to_dict(),
            evaluate_rule(
                VERSIONED_TERMS_RULE, [self.table], references=references
            ).to_dict(),
        )

    def test_fallback_uses_the_selected_packages(self):
        # The null version falls back to the selected 2024 body —
        # `C25A` fails there too.
        result = evaluate_rule(
            VERSIONED_TERMS_RULE,
            [self.table],
            references=ReferenceData(
                ct_packages=[self.sdtm_2024, self.sdtm_2025],
                selected_ct_packages=["sdtmct-2024-09-27"],
            ),
        )
        (report,) = result.reports
        self.assertEqual(len(report.findings), 2)
        self.assertEqual(report.findings[0].values["TSVALCD"], "C25A")
        self.assertIsNone(report.findings[1].values["TSVCDVER"])


T09_CT = json.dumps(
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
                "conceptId": "C77777",
                "submissionValue": "NONEXT",
                "extensible": "false",
                "terms": [
                    {"conceptId": "C70001", "submissionValue": "aa"},
                    {"conceptId": "C70002", "submissionValue": "bb"},
                ],
            },
        ],
    }
)

T09_RULE = """\
Core: {Id: CT-T09, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Check:
  all:
    - name: PPORRESU
      operator: is_not_contained_by
      value: $units
    - name: $ext
      operator: equal_to
      value: false
Operations:
  - id: $units
    operator: codelist_terms
    codelists: [NONEXT]
    level: term
    returntype: value
  - id: $ext
    operator: codelist_extensible
    codelist: NONEXT
Outcome:
  Message: not a listed unit
  Output Variables: [PPORRESU, $ext]
Rule Type: Record Data
Scope:
  Classes: {Include: [FINDINGS]}
  Domains: {Include: [PP]}
Sensitivity: Record
"""


class CodelistTermsRuleTests(unittest.TestCase):
    """The upstream-shaped pair: `codelist_terms` feeds the
    membership leaf and `codelist_extensible` the Boolean leaf."""

    @classmethod
    def setUpClass(cls):
        cls.package = CtMetadata.from_json("sdtmct-2024-09-27", T09_CT)

    def _references(self, **kwargs):
        return ReferenceData(ct_packages=[self.package], **kwargs)

    def test_yaml_rule_fails_unlisted_units_when_not_extensible(self):
        result = evaluate_rule(
            T09_RULE,
            [_pp([("Clearance", "aa"), ("Clearance", "furlong")])],
            references=self._references(),
        )
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(
            finding.values, {"PPORRESU": "furlong", "$ext": False}
        )

    def test_extensible_list_never_violates(self):
        result = evaluate_rule(
            T09_RULE.replace("NONEXT", "PKUNIT"),
            [_pp([("Clearance", "furlong")])],
            references=self._references(),
        )
        (report,) = result.reports
        self.assertEqual(report.outcome, "pass")

    def test_programmatic_rule_matches_yaml(self):
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [
                    Operator.is_not_contained_by("PPORRESU", set_id="$units"),
                    Operator.equal_to("$ext", value=pa.scalar(False)),
                ]
            ),
            message="not a listed unit",
            sensitivity="record",
            rule_id="CT-T09",
            output_variables=["PPORRESU", "$ext"],
            operations=[
                ops.codelist_terms(
                    "$units", codelists=["NONEXT"], level="term", returntype="value"
                ),
                ops.codelist_extensible("$ext", codelist="NONEXT"),
            ],
        )
        table = _pp([("Clearance", "aa"), ("Clearance", "furlong")])
        self.assertEqual(
            rule.evaluate([table], references=self._references()).to_dict(),
            evaluate_rule(T09_RULE, [table], references=self._references()).to_dict(),
        )

    def test_multiple_packages_without_selection_are_unresolved(self):
        other = CtMetadata.from_json("sdtmct-2025-03-28", T09_CT.replace(
            "2024-09-27", "2025-03-28"
        ))
        result = evaluate_rule(
            T09_RULE,
            [_pp([("Clearance", "aa")])],
            references=ReferenceData(ct_packages=[self.package, other]),
        )
        (report,) = result.reports
        self.assertEqual(report.status, "incomplete")
        self.assertEqual(report.diagnostic.code, "unresolved_reference")
        # The declared single package resolves the ambiguity.
        result = evaluate_rule(
            T09_RULE.replace(
                "    returntype: value\n",
                "    returntype: value\n    ct_packages: [sdtmct-2024-09-27]\n",
            ).replace(
                "    codelist: NONEXT\n",
                "    codelist: NONEXT\n    ct_packages: [sdtmct-2024-09-27]\n",
            ),
            [_pp([("Clearance", "aa")])],
            references=ReferenceData(ct_packages=[self.package, other]),
        )
        (report,) = result.reports
        self.assertEqual(report.status, "succeeded")
        # The programmatic form pins the same package.
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.is_not_contained_by("PPORRESU", set_id="$units")]
            ),
            message="not a listed unit",
            sensitivity="record",
            operations=[
                ops.codelist_terms(
                    "$units",
                    codelists=["NONEXT"],
                    level="term",
                    returntype="value",
                    ct_package="sdtmct-2024-09-27",
                )
            ],
        )
        result = rule.evaluate(
            [_pp([("Clearance", "aa")])],
            references=ReferenceData(ct_packages=[self.package, other]),
        )
        (report,) = result.reports
        self.assertEqual(report.status, "succeeded")


T10_DEFINE = """<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1">
<ItemGroupDef OID="IG.PP" Name="PP"/>
<CodeList OID="CL.UNIT" Name="Unit">
  <EnumeratedItem CodedValue="mg" def:ExtendedValue="Yes"/>
  <EnumeratedItem CodedValue="g" def:ExtendedValue="Yes"/>
  <Alias Context="nci:ExtCodeID" Name="C71620"/>
</CodeList>
</MetaDataVersion></Study></ODM>
"""

T10_RULE = """Core: {Id: CT-T10, Version: "1", Status: Draft}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Check:
  all:
    - name: PPORRESU
      operator: is_not_contained_by
      value: $ext_values
Operations:
  - id: $ext_values
    operator: define_extensible_codelists
    codelists: [unit]
Outcome:
  Message: not an extensible term
  Output Variables: [PPORRESU, $ext_values]
Rule Type: Record Data
Scope:
  Classes: {Include: [FINDINGS]}
  Domains: {Include: [PP]}
Sensitivity: Record
"""


class DefineExtensibleCodelistsRuleTests(unittest.TestCase):
    def setUp(self):
        self.references = ReferenceData(
            define=DefineMetadata.from_xml(T10_DEFINE)
        )

    def test_yaml_rule_needs_no_ct_package(self):
        result = evaluate_rule(
            T10_RULE,
            [_pp([("Clearance", "mg"), ("Clearance", "furlong")])],
            references=self.references,
        )
        (report,) = result.reports
        self.assertEqual((report.status, report.outcome), ("succeeded", "fail"))
        (finding,) = report.findings
        self.assertEqual(finding.values["PPORRESU"], "furlong")
        self.assertEqual(finding.values["$ext_values"], ["mg", "g"])

    def test_programmatic_rule_matches_yaml(self):
        rule = Rule.record_data(
            check=BooleanLogic.all(
                [Operator.is_not_contained_by("PPORRESU", set_id="$ext_values")]
            ),
            message="not an extensible term",
            sensitivity="record",
            rule_id="CT-T10",
            output_variables=["PPORRESU", "$ext_values"],
            operations=[
                ops.define_extensible_codelists("$ext_values", codelists=["unit"])
            ],
        )
        table = _pp([("Clearance", "mg"), ("Clearance", "furlong")])
        self.assertEqual(
            rule.evaluate([table], references=self.references).to_dict(),
            evaluate_rule(T10_RULE, [table], references=self.references).to_dict(),
        )

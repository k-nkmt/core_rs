import json
import sys
import tempfile
import unittest
from hashlib import sha256
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))

import pyarrow as pa
from core_rs import ReferenceData

from published_inputs import (
    ATC_FIXTURE_FILES, ATC_FIXTURE_SOURCE, ATC_FIXTURE_WORKBOOKS,
    Case, atc_fixture_dictionary, class_for, discover,
    fixture_dataset_attributes, fixture_domain, load_ct, references, run_case,
    _load_ct_normalized,
)


def fixture_table(name, columns=(), row=None):
    arrays = {column: [row.get(column)] if row else [] for column in columns}
    return pa.table(arrays).replace_schema_metadata({b"name": name.encode()})


class PublishedInputTests(unittest.TestCase):
    def test_missing_ambiguous_and_invalid_inputs_remain_in_the_inventory(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            rule = root / "CORE-000529"
            (rule / "positive" / "01").mkdir(parents=True)
            for label, names in (("02", ("a.xlsx", "b.xlsx")), ("03", ("bad.xlsx",))):
                data = rule / "positive" / label / "data"
                data.mkdir(parents=True)
                for name in names:
                    (data / name).write_text("not an xlsx")
            cases = discover(root)
            self.assertEqual([c.id for c in cases], [
                "CORE-000529/positive/01", "CORE-000529/positive/02", "CORE-000529/positive/03",
            ])
            results = [run_case(case, None)[0] for case in cases]
            self.assertIn("found none", results[0]["diagnostic"]["message"])
            self.assertIn("a.xlsx, b.xlsx", results[1]["diagnostic"]["message"])
            self.assertEqual(results[2]["diagnostic"]["code"], "BadZipFile")

    def test_all_declared_tables_and_original_worksheet_rows_reach_runner(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            rule = root / "CORE-000529"
            data = rule / "positive" / "02" / "data"
            data.mkdir(parents=True)
            (data / "original.xlsx").touch()
            (rule / "r.yml").write_text("original YAML")
            sheets = {
                "Datasets": {
                    1: {"A": "Filename", "B": "Label"},
                    2: {"A": "dm.xpt", "B": "Demographics"},
                    3: {"A": "lb.xpt", "B": "Laboratory"},
                },
                "Library": {
                    1: {"A": "Product", "B": "Version"},
                    2: {"A": "sdtmig", "B": "3-4"},
                    3: {"A": "sdtmct", "B": "2024-09-27"},
                },
            }
            for name in ("dm.xpt", "lb.xpt"):
                sheets[name] = {
                    1: {"A": "USUBJID", "B": None}, 2: {"A": "Subject ID"},
                    3: {"A": "Char"}, 4: {"A": 4}, 5: {"A": "001"}, 9: {"A": "002"},
                }
            options = SimpleNamespace(root=root, ct_dir=None, library_dir=None)
            with patch("published_inputs.workbook", return_value=sheets), patch(
                "published_inputs._evaluate_rule_with_match_origins"
            ) as evaluate:
                evaluation = MagicMock()
                evaluate.return_value = (evaluation, [])
                evaluation.to_dict.return_value = {
                    "status": "accepted", "reports": [{"status": "succeeded"}],
                }
                result, _, positions = run_case(discover(root)[0], options)
            self.assertEqual(result["execution"], "succeeded")
            self.assertEqual(positions, {"dm.xpt": [5, 9], "lb.xpt": [5, 9]})
            yaml, tables = evaluate.call_args.args
            self.assertEqual(yaml, "original YAML")
            self.assertEqual([t.schema.metadata[b"file_name"] for t in tables], [b"dm.xpt", b"lb.xpt"])
            self.assertEqual([t.schema.metadata[b"domain"] for t in tables], [b"DM", b"LB"])
            self.assertEqual(
                [(entry["domain"], entry["domain_source"]) for entry in result["datasets"]],
                [("DM", "two-character filename fallback"),
                 ("LB", "two-character filename fallback")],
            )
            self.assertEqual(tables[0]["USUBJID"].to_pylist(), ["001", "002"])
            self.assertEqual(tables[0].schema.field("USUBJID").metadata[b"length"], b"4")
            self.assertTrue(any("sdtmct-2024-09-27" in note for note in result["reference_notes"]))

    def test_unii_consumer_rules_route_to_the_dictionary_loader(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            case = Case(root / "CORE-999999" / "positive" / "01", "CORE-999999", "positive")
            options = SimpleNamespace(root=root, ct_dir=None, library_dir=None, unii_dir=None)
            dictionary = object()
            with patch("published_inputs.load_dictionary", return_value=(dictionary, {}, "10Apr2026", ["unii-file"])) as load, patch(
                "published_inputs.ReferenceData"
            ) as reference_data:
                refs, _, _, supplied, notes = references(case, {}, options, rule={
                    "Check": {"all": [{"operator": "is_not_valid_unii_term_reference"}]},
                })
            load.assert_called_once_with(root, "unii", None)
            self.assertIs(refs, reference_data.return_value)
            self.assertEqual(
                reference_data.call_args.kwargs["external_dictionaries"], [dictionary]
            )
            self.assertEqual(supplied, [{"id": "unii-10Apr2026", "files": ["unii-file"]}])
            self.assertEqual(notes, [])

    def test_fixture_dataset_attributes_derive_unambiguous_kinds(self):
        cases = [
            ("DM", ("DOMAIN", "USUBJID"), {"DOMAIN": "DM"}, {"dataset_kind": "regular"}),
            (
                "SUPPAE",
                ("RDOMAIN", "IDVAR"),
                {"RDOMAIN": "AE"},
                {"dataset_kind": "supplemental", "parent_domain": "AE"},
            ),
            (
                "QSX",
                ("DOMAIN",),
                {"DOMAIN": "QS"},
                {"dataset_kind": "split", "parent_domain": "QS"},
            ),
            (
                "APQS",
                ("DOMAIN", "APID"),
                {"DOMAIN": "APQS", "APID": "AP1"},
                {"dataset_kind": "associated_persons", "parent_domain": "QS"},
            ),
            (
                "APQSX",
                ("DOMAIN", "APID"),
                {"DOMAIN": "APQS", "APID": "AP1"},
                {"dataset_kind": "associated_persons_split", "parent_domain": "QS"},
            ),
            # An AP dataset may also carry the bare parent domain.
            (
                "APQS",
                ("DOMAIN", "APID"),
                {"DOMAIN": "QS", "APID": "AP1"},
                {"dataset_kind": "associated_persons", "parent_domain": "QS"},
            ),
        ]
        for name, columns, row, expected in cases:
            with self.subTest(name=name):
                self.assertEqual(
                    fixture_dataset_attributes(fixture_table(name, columns, row)),
                    expected,
                )
        # APID alone does not make a table derived: POOLDEF is regular.
        self.assertEqual(
            fixture_dataset_attributes(
                fixture_table("POOLDEF", ("POOLID", "APID"), {"POOLID": "P1", "APID": "A1"}),
                domain="POOLDEF",
            ),
            {"dataset_kind": "regular"},
        )
        # APRELSUB is its own AP domain derived from RELSUB.
        self.assertEqual(
            fixture_dataset_attributes(
                fixture_table("APRELSUB", ("IDVAR",), {"IDVAR": "1"}), domain="APRELSUB"
            ),
            {"dataset_kind": "associated_persons", "parent_domain": "RELSUB"},
        )

    def test_bad_name_length_does_not_hide_the_fixture_dataset_kind(self):
        columns = ('STUDYID', 'RDOMAIN', 'IDVAR', 'IDVARVAL', 'QNAM', 'QLABEL', 'QVAL')
        table = fixture_table('SUPPQSCQI', columns, {'RDOMAIN': 'QS'})
        self.assertEqual(fixture_domain(table, {}, {})[0], 'SUPPQSCQI')
        self.assertEqual(fixture_dataset_attributes(table), {'dataset_kind': 'supplemental', 'parent_domain': 'QS'})
        table = fixture_table('SUPPQSCQI', columns, {'RDOMAIN': 'AE'})
        self.assertEqual(fixture_domain(table, {}, {})[0], 'SUPPQSCQI')
        self.assertEqual(fixture_dataset_attributes(table), {'dataset_kind': 'supplemental'})
        table = fixture_table('QSCGI2', ('DOMAIN', 'STUDYID', 'USUBJID'), {'DOMAIN': 'QS'})
        self.assertEqual(fixture_dataset_attributes(table), {'dataset_kind': 'split', 'parent_domain': 'QS'})

    def test_supplemental_prefix_does_not_require_a_matching_rdomain(self):
        columns = ("RDOMAIN",)
        for name, row in [
            ("SUPPAEX", {"RDOMAIN": "AE"}),
            ("SQAPQS", {"RDOMAIN": "APQS"}),
            ("SUPPAE", {"RDOMAIN": "LB"}),
        ]:
            with self.subTest(name=name):
                table = fixture_table(name, columns, row)
                self.assertEqual(
                    fixture_domain(table, {}, {}),
                    (name, "supplemental dataset filename prefix"),
                )
                self.assertEqual(
                    fixture_dataset_attributes(table),
                    {"dataset_kind": "supplemental"},
                )

    def test_apid_marks_associated_persons_even_with_a_broken_domain(self):
        cases = [
            # The malformed cell stays the verbatim domain, while the
            # filename still identifies the AP parent.
            ("APLB", "APLBB", {"dataset_kind": "associated_persons", "parent_domain": "LB"}),
            # A non-split AP dataset whose domain equals its filename is
            # not an associated-persons split merely because its name is
            # longer than four characters.
            ("APMHE", "APMHE", {"dataset_kind": "associated_persons"}),
            # A longer AP name remains split when its domain does not
            # equal the dataset name.
            ("APMHEX", "APMHE", {"dataset_kind": "associated_persons_split", "parent_domain": "MH"}),
        ]
        for name, domain, expected in cases:
            with self.subTest(name=name):
                table = fixture_table(name, ("DOMAIN", "APID"), {"DOMAIN": domain, "APID": "AP1"})
                self.assertEqual(fixture_dataset_attributes(table), expected)

    def test_fixture_dataset_attributes_stay_silent_on_unknown_inputs(self):
        cases = [
            # No data row: nothing to read.
            ("DM", ("DOMAIN",), None),
            # A name unrelated to its first DOMAIN cell.
            ("XX", ("DOMAIN",), {"DOMAIN": "DM"}),
        ]
        for name, columns, row in cases:
            with self.subTest(name=name):
                self.assertEqual(
                    fixture_dataset_attributes(fixture_table(name, columns, row)),
                    {},
                )

    def test_fixture_domain_resolves_scope_in_declared_order(self):
        cases = [
            # An explicit Datasets.Domain wins over the first data row.
            ("DM", {"Domain": "XX"}, ("DOMAIN",), {"DOMAIN": "DM"},
             ("XX", "Datasets.Domain")),
            # The first-row DOMAIN is verbatim even when it is not a
            # valid or library-known domain.
            ("LB", {}, ("DOMAIN",), {"DOMAIN": "AE"},
             ("AE", "first data row DOMAIN")),
            ("DM", {}, ("DOMAIN",), {"DOMAIN": "DMAAA"},
             ("DMAAA", "first data row DOMAIN")),
            # A null first row falls back to the two-character filename.
            ("DM", {}, ("DOMAIN",), {"DOMAIN": None},
             ("DM", "two-character filename fallback")),
            # A longer first row matching an IG dataset name still wins.
            ("XYZZX", {}, ("DOMAIN",), {"DOMAIN": "APQS"},
             ("APQS", "first data row DOMAIN")),
            # Split datasets keep their parent domain.
            ("QSX", {}, ("DOMAIN",), {"DOMAIN": "QS"},
             ("QS", "first data row DOMAIN")),
            # Relationship table names are identities, not domain codes.
            ("RELREC", {}, ("USUBJID",), {"USUBJID": "01"},
             ("RELREC", "standard relationship dataset name")),
            # POOLDEF carries no DOMAIN column; its name is the domain.
            ("POOLDEF", {}, ("POOLID",), {"POOLID": "P1"},
             ("POOLDEF", "standard relationship dataset name")),
            # A supplemental name verified by RDOMAIN is its own domain.
            ("SUPPAE", {}, ("RDOMAIN",), {"RDOMAIN": "AE"},
             ("SUPPAE", "supplemental dataset name verified by first data row RDOMAIN")),
            # A conflicting RDOMAIN does not remove the SUPP prefix scope.
            ("SUPPAE", {}, ("RDOMAIN",), {"RDOMAIN": "LB"},
             ("SUPPAE", "supplemental dataset filename prefix")),
            # A long name with no data signal stays unresolved.
            ("XYZZX", {}, ("USUBJID",), None, (None, None)),
        ]
        for name, attrs, columns, row, expected in cases:
            with self.subTest(name=name):
                self.assertEqual(
                    fixture_domain(
                        fixture_table(name, columns, row), attrs, {"APQS": "ASSOCIATED PERSONS"}
                    ),
                    expected,
                )

    def test_class_for_falls_back_to_the_resolved_domain(self):
        classes = {"LB": "FINDINGS"}
        # A resolved standard domain supplies the class when the stem does not.
        self.assertEqual(
            class_for(("sdtmig", "3-4"), classes, "lb1.xpt", {}, domain="LB"),
            ("FINDINGS", "Library sdtmig-3-4 via domain LB"),
        )
        # An exact dataset-name match still wins over the resolved domain.
        self.assertEqual(
            class_for(("sdtmig", "3-4"), {"LB1": "CUSTOM", **classes}, "lb1.xpt", {}, domain="LB"),
            ("CUSTOM", "Library sdtmig-3-4"),
        )

    def test_class_for_linked_model_fallback_preserves_ig_precedence(self):
        model = {'TX': ('TRIAL DESIGN', 'sdtm-2-0'), 'DM': ('TRIAL DESIGN', 'sdtm-2-0')}
        self.assertEqual(
            class_for(
                ('sdtmig', '3-4'), {'DM': 'SPECIAL PURPOSE'}, 'tx.xpt', {},
                domain='TX', model_classes=model,
            ),
            ('TRIAL DESIGN', 'Library linked model sdtm-2-0'),
        )
        self.assertEqual(
            class_for(
                ('sdtmig', '3-4'), {'DM': 'SPECIAL PURPOSE'}, 'dm.xpt', {},
                domain='DM', model_classes=model,
            ),
            ('SPECIAL PURPOSE', 'Library sdtmig-3-4'),
        )

    def test_class_for_uses_unambiguous_topic_columns_of_regular_custom_domains(self):
        ig, classes = ('sdtmig', '3-4'), {'LB': 'FINDINGS'}
        for names, attrs, kind, expected in (
            (['XYTESTCD'], {}, 'regular', ('FINDINGS', 'SDTM topic columns: XYTESTCD')),
            (['XYTESTCD', 'XYOBJ'], {}, 'regular',
             ('FINDINGS ABOUT', 'SDTM topic columns: XYTESTCD, XYOBJ')),
            (['XYTERM'], {}, 'regular', ('EVENTS', 'SDTM topic columns: XYTERM')),
            (['XYTRT'], {}, 'regular', ('INTERVENTIONS', 'SDTM topic columns: XYTRT')),
            (['XYTESTCD', 'XYTERM'], {}, 'regular', (None, None)),
            (['XYTESTCD'], {}, 'split', (None, None)),
            (['XYTEST'], {}, 'regular', (None, None)),
            (['LBTESTCD'], {}, 'regular', (None, None)),
            (['XYTESTCD'], {'Class': 'EVENTS'}, 'regular', ('EVENTS', 'Datasets.Class')),
        ):
            with self.subTest(names=names, attrs=attrs, kind=kind):
                self.assertEqual(class_for(
                    ig, classes, 'xy.xpt', attrs,
                    domain='XY', dataset_kind=kind, columns=names,
                ), expected)
        self.assertEqual(class_for(
            ig, {**classes, 'XY': 'EVENTS'}, 'xy.xpt', {},
            domain='XY', dataset_kind='regular', columns=['XYTESTCD'],
        ), ('EVENTS', 'Library sdtmig-3-4'))

    def test_class_for_falls_back_to_suppqual_for_supp_names(self):
        ig = ("sdtmig", "3-4")
        classes = {"SUPPQUAL": "RELATIONSHIP"}
        self.assertEqual(
            class_for(ig, classes, "supplb.xpt", {}),
            ("RELATIONSHIP", "Library sdtmig-3-4 via SUPPQUAL"),
        )
        # An explicit Datasets.Class still wins.
        self.assertEqual(
            class_for(ig, classes, "supplb.xpt", {"Class": "MY CLASS"}),
            ("MY CLASS", "Datasets.Class"),
        )
        # An exact standard-domain match wins over the SUPPQUAL fallback.
        self.assertEqual(
            class_for(
                ig,
                {"SUPPLB": "SUPPLEMENTAL", "SUPPQUAL": "RELATIONSHIP"},
                "supplb.xpt",
                {},
            ),
            ("SUPPLEMENTAL", "Library sdtmig-3-4"),
        )
        # Non-SUPP names never reach the SUPPQUAL fallback.
        self.assertEqual(
            class_for(ig, classes, "lb.xpt", {}),
            (None, None),
        )

    def test_row_ct_body_does_not_replace_library_fallback(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            rule = root / "CORE-999999"
            data = rule / "negative" / "02" / "data"
            data.mkdir(parents=True)
            (data / "original.xlsx").touch()
            (rule / "r.yml").write_text("""\
Check:
  all:
    - {name: TSVCDREF, operator: equal_to, value: CDISC CT, value_is_literal: true}
    - {name: $terms, operator: non_empty}
    - {name: TSVALCD, operator: is_not_contained_by, value: $terms}
Operations:
  - id: $terms
    operator: get_codelist_attributes
    name: TSVCDREF
    ct_attribute: Term CCODE
    version: TSVCDVER
Core:
  Id: CORE-999999
  Status: Published
  Version: '1'
Description: Invalid code
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Outcome: {Message: Invalid code, Output Variables: [TSVALCD]}
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - TS
Sensitivity: Record
""")
            for date, code in (("2016-06-24", "C11111"), ("2024-09-27", "C22222")):
                (root / f"sdtmct-{date}.json").write_text(json.dumps({
                    "version": date,
                    "codelists": [{
                        "conceptId": "C10000", "submissionValue": "TEST",
                        "terms": [{"conceptId": code, "submissionValue": code}],
                    }],
                }))
            sheets = {
                "Datasets": {1: {"A": "Filename"}, 2: {"A": "ts.xpt"}},
                "Library": {1: {"A": "Product", "B": "Version"},
                            2: {"A": "sdtmct", "B": "2024-09-27"}},
                "ts.xpt": {
                    1: {"A": "TSVCDREF", "B": "TSVCDVER", "C": "TSVALCD"},
                    2: {}, 3: {"A": "Char", "B": "Char", "C": "Char"}, 4: {},
                    5: {"A": "CDISC CT", "B": "2016-06-24", "C": "C11111"},
                    6: {"A": "CDISC CT", "B": "2016-06-24", "C": "C22222"},
                    7: {"A": "CDISC CT", "C": "C11111"},
                    8: {"A": "CDISC CT", "B": "2025-09-26", "C": "C22222"},
                    9: {"A": "OTHER", "B": "2025-12-31", "C": "C11111"},
                },
            }
            options = SimpleNamespace(root=root, ct_dir=root, library_dir=None)
            with patch("published_inputs.workbook", return_value=sheets):
                result, _, _ = run_case(discover(root)[0], options)
            self.assertEqual(result["execution"], "succeeded", result)
            report, = result["result"]["reports"]
            self.assertEqual(report["findings"], [
                {"row_number": 2, "values": {"TSVALCD": "C22222"}},
                {"row_number": 3, "values": {"TSVALCD": "C11111"}},
            ])
            self.assertEqual(result["references"], [
                {"id": "sdtmct-2024-09-27", "files": [str(root / "sdtmct-2024-09-27.json")]},
                {"id": "sdtmct-2016-06-24", "files": [str(root / "sdtmct-2016-06-24.json")],
                 "source": "ts.xpt!B5"},
            ])
            note, = result["reference_notes"]
            self.assertIn("ts.xpt!B8: sdtmct-2025-09-26:", note)

    def test_references_uses_only_the_row_2_ig_and_later_ct_rows(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            library_dir, ct_dir = root / "library", root / "ct"
            case = Case(root / "CORE-000529" / "positive" / "01", "CORE-000529", "positive")
            sheets = {
                "Library": {
                    1: {"A": "Product", "B": "Version"},
                    2: {"A": "sdtmig", "B": "3-2"},
                    3: {"A": "sdtmig", "B": "3-3"},
                    4: {"A": "sdtmct", "B": "2024-09-27"},
                }
            }
            library, ct = object(), object()
            options = SimpleNamespace(root=root, ct_dir=ct_dir, library_dir=library_dir)
            with patch(
                "published_inputs.load_ig",
                return_value=(library, {"DM": "SPECIAL PURPOSE"}, ["ig-file"]),
            ) as load_ig, patch(
                "published_inputs.load_ct", return_value=(ct, "ct-file")
            ) as load_ct, patch("published_inputs.ReferenceData") as reference_data:
                refs, ig, classes, supplied, notes = references(case, sheets, options)
            load_ig.assert_called_once_with(library_dir, "sdtmig", "3-2")
            load_ct.assert_called_once_with(ct_dir, "sdtmct-2024-09-27")
            self.assertEqual(ig, ("sdtmig", "3-2"))
            self.assertEqual(classes, {"DM": "SPECIAL PURPOSE"})
            self.assertEqual(
                supplied,
                [
                    {"id": "sdtmig-3-2", "files": ["ig-file"]},
                    {"id": "sdtmct-2024-09-27", "files": ["ct-file"]},
                ],
            )
            self.assertTrue(
                any("row 3" in note and "sdtmig-3-3" in note for note in notes)
            )
            kwargs = reference_data.call_args.kwargs
            self.assertIs(kwargs["library"], library)
            self.assertEqual(kwargs["ct_packages"], [ct])
            self.assertEqual(kwargs["selected_ct_packages"], ["sdtmct-2024-09-27"])
            self.assertIs(refs, reference_data.return_value)

    def test_explicit_dummy_dictionary_directories_load_without_synthetic_provenance(self):
        repository = Path(__file__).resolve().parents[2]
        fixture_root = repository / "tests" / "fixtures" / "published_dictionaries"
        for family, number, operator, version, file_count in (
            ("meddra", "002008", "is_not_valid_meddra_term_reference", "0.0", 6),
            ("whodrug", "002103", "is_not_valid_whodrug_term_reference", "20990101", 4),
        ):
            with self.subTest(family=family), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                rule_id = f"CORE-{number}"
                case = Case(root / rule_id / "positive" / "01", rule_id, "positive")
                rule = {"Check": {"operator": operator}}
                directory = fixture_root / family
                options = SimpleNamespace(
                    root=root, ct_dir=None, library_dir=None,
                    **{f"{family}_dir": directory},
                )
                with patch("published_inputs.ReferenceData") as reference_data:
                    _, _, _, supplied, notes = references(case, {}, options, rule=rule)
                self.assertEqual(notes, [])
                (reference,) = supplied
                self.assertEqual(reference["id"], f"{family}-{version}")
                self.assertNotIn("kind", reference)
                self.assertEqual(len(reference["files"]), file_count)
                self.assertTrue(all(Path(path).is_file() for path in reference["files"]))
                (dictionary,) = reference_data.call_args.kwargs["external_dictionaries"]
                self.assertEqual(dictionary.version, version)

    def test_load_ct_searches_repeated_directories_in_order(self):
        repository = Path(__file__).resolve().parents[2]
        source = repository / "tests" / "fixtures" / "published_ct" / "sdtmct-2025-09-26.json"
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            first, second = root / "first", root / "second"
            first.mkdir()
            second.mkdir()
            target = second / source.name
            target.write_bytes(source.read_bytes())
            ct, path = load_ct((first, second), "sdtmct-2025-09-26")
            self.assertEqual(path, str(target))
            _load_ct_normalized.cache_clear()
            first_target = first / source.name
            first_target.write_bytes(source.read_bytes())
            ct, path = load_ct((first, second), "sdtmct-2025-09-26")
            self.assertEqual(path, str(first_target))
            ct, path = load_ct(first, "sdtmct-2025-09-26")
            self.assertEqual(path, str(first_target))
        _load_ct_normalized.cache_clear()
        with tempfile.TemporaryDirectory() as temporary:
            with self.assertRaisesRegex(ValueError, "not found"):
                load_ct((Path(temporary),), "sdtmct-2025-09-26")

    def test_pinned_workbook_uses_the_synthetic_atc_dictionary(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            workbook_path = root / "original.xlsx"
            workbook_path.write_bytes(b"not-a-real-xlsx")
            digest = sha256(b"not-a-real-xlsx").hexdigest()
            case = Case(root / "CORE-002052" / "positive" / "01", "CORE-002052", "positive")
            record = {"workbook": str(workbook_path)}
            options = SimpleNamespace(
                root=root, ct_dir=None, library_dir=None, whodrug_dir=None
            )
            with patch.dict(
                "published_inputs.ATC_FIXTURE_WORKBOOKS", {case.id: digest}
            ), patch("published_inputs.load_dictionary") as load, patch(
                "published_inputs.ReferenceData"
            ) as reference_data:
                refs, _, _, supplied, notes = references(case, {}, options, record=record, rule={
                    "Check": {"all": [{"operator": "is_not_valid_whodrug_level_reference"}]},
                })
            load.assert_not_called()
            dictionary = reference_data.call_args.kwargs["external_dictionaries"][0]
            # The cached synthetic dictionary is a real instance built
            # from the public ATC index entry, marked with an artificial
            # release token — never a licensed distribution.
            self.assertIs(dictionary, atc_fixture_dictionary())
            self.assertEqual(dictionary.version, "20990101")
            self.assertEqual(supplied, [{
                "id": "whodrug-synthetic-c3-atc-b01ac", "kind": "synthetic",
                "files": [name for name, _ in ATC_FIXTURE_FILES],
                "source": ATC_FIXTURE_SOURCE,
                "reason": "Use the public ATC code and label in C3 layout to "
                          "exercise class lookup; not a licensed release",
            }])
            self.assertEqual(notes, [])
            self.assertIs(refs, reference_data.return_value)

    def test_synthetic_atc_fallback_needs_matching_bytes_and_no_directory(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            case = Case(root / "CORE-002052" / "positive" / "01", "CORE-002052", "positive")
            # Bytes that do not match the pinned digest still go to the
            # ordinary licensed loader — the fallback never substitutes.
            workbook_path = root / "other.xlsx"
            workbook_path.write_bytes(b"different-bytes")
            directory = root / "whodrug"
            dictionary, record = object(), {"workbook": str(workbook_path)}
            for options, expected in [
                (SimpleNamespace(root=root, ct_dir=None, library_dir=None, whodrug_dir=None), None),
                (SimpleNamespace(root=root, ct_dir=None, library_dir=None, whodrug_dir=directory), directory),
            ]:
                with patch(
                    "published_inputs.load_dictionary",
                    return_value=(dictionary, {}, "20220301", ["Version.csv"]),
                ) as load, patch("published_inputs.ReferenceData") as reference_data:
                    references(case, {}, options, record=record, rule={
                        "Check": {"all": [{"operator": "is_not_valid_whodrug_level_reference"}]},
                    })
                load.assert_called_once_with(root, "whodrug", expected)
                self.assertEqual(
                    reference_data.call_args.kwargs["external_dictionaries"], [dictionary]
                )

    def test_meddra_consumer_rules_route_to_the_dictionary_loader(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            meddra_dir = root / "meddra"
            case = Case(root / "CORE-002010" / "positive" / "01", "CORE-002010", "positive")
            options = SimpleNamespace(
                root=root, ct_dir=None, library_dir=None, meddra_dir=meddra_dir
            )
            dictionary = object()
            with patch(
                "published_inputs.load_dictionary",
                return_value=(dictionary, {}, "29.0", ["pt.asc"]),
            ) as load, patch("published_inputs.ReferenceData") as reference_data:
                refs, _, _, supplied, notes = references(case, {}, options, rule={
                    "Check": {"any": [{"operator": "is_not_valid_meddra_term_reference",
                                       "filter_attribute": "term_type", "filter_value": "PT"}]},
                })
            load.assert_called_once_with(root, "meddra", meddra_dir)
            self.assertEqual(
                reference_data.call_args.kwargs["external_dictionaries"], [dictionary]
            )
            self.assertEqual(supplied, [{"id": "meddra-29.0", "files": ["pt.asc"]}])
            self.assertEqual(notes, [])
            self.assertIs(refs, reference_data.return_value)

    def test_ct_catalog_supplies_package_ids_without_loading_bodies(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            case = Case(root / "CORE-002111" / "positive" / "01", "CORE-002111", "positive")
            catalog = root / "ct-catalog.json"
            catalog.write_bytes(
                b'{"source":"official snapshot","package_ids":["sdtmct-2021-03-26"]}'
            )
            options = SimpleNamespace(
                root=root, ct_dir=None, library_dir=None, ct_catalog=catalog
            )
            with patch("published_inputs.load_ct") as load_ct, patch(
                "published_inputs.ReferenceData", wraps=ReferenceData
            ) as reference_data:
                refs, _, _, supplied, notes = references(case, {}, options)
            # The catalog passes package IDs only: no CT body is loaded
            # and no selection is manufactured.
            load_ct.assert_not_called()
            self.assertEqual(notes, [])
            self.assertEqual(
                supplied,
                [{
                    "id": "ct-package-id-catalog",
                    "kind": "ct_catalog",
                    "files": [str(catalog)],
                    "source": "official snapshot",
                    "sha256": sha256(catalog.read_bytes()).hexdigest(),
                }],
            )
            for call in reference_data.call_args_list:
                self.assertEqual(set(call.kwargs), {"ct_catalog"})
            self.assertEqual(
                reference_data.call_args.kwargs,
                {"ct_catalog": ["sdtmct-2021-03-26"]},
            )
            self.assertIsInstance(refs, ReferenceData)

    def test_ct_catalog_rejects_a_malformed_package_date(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            case = Case(root / "CORE-002111" / "positive" / "01", "CORE-002111", "positive")
            catalog = root / "ct-catalog-bad.json"
            catalog.write_bytes(
                b'{"source":"official snapshot","package_ids":["sdtmct-2021-02-30"]}'
            )
            options = SimpleNamespace(
                root=root, ct_dir=None, library_dir=None, ct_catalog=catalog
            )
            _, _, _, supplied, notes = references(case, {}, options)
            # The engine's package-ID parser rejects the impossible
            # calendar date; the catalog contributes nothing.
            self.assertEqual(supplied, [])
            self.assertEqual(len(notes), 1)
            self.assertIn(str(catalog), notes[0])
            self.assertIn("2021-02-30", notes[0])

    def test_tig_library_row_loads_its_substandard_identity(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            library_dir = root / "library"
            library_dir.mkdir()
            ig_path = library_dir / "tig-1-0-sdtm.json"
            ig_path.write_text(
                '{"version":"1-0","_links":{"self":{"href":'
                '"/mdr/integrated/tig/1-0/sdtm"}},"classes":[]}'
            )
            case = Case(root / "CORE-000001" / "positive" / "01", "CORE-000001", "positive")
            sheets = {
                "Library": {
                    1: {"A": "Product", "B": "Version", "C": "Substandard"},
                    2: {"A": "tig", "B": "1-0", "C": "SDTM"},
                }
            }
            options = SimpleNamespace(root=root, ct_dir=None, library_dir=library_dir)
            refs, ig, classes, supplied, notes = references(case, sheets, options)
            self.assertEqual(notes, [])
            self.assertEqual(ig, ("tig", "1-0"))
            self.assertEqual(
                supplied, [{"id": "tig-1-0-sdtm", "files": [str(ig_path)]}]
            )

import sys
import unittest
from decimal import Decimal
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tools"))

from published_comparison import source_number_agrees
from published_row_eval import _meddra_code_cell, _parse_meddra_files, _parse_whodrug_files

REPOSITORY = Path(__file__).resolve().parents[2]
DICTIONARIES = REPOSITORY / "tests" / "fixtures" / "published_dictionaries"


class PublishedBatch5ATests(unittest.TestCase):
    def test_meddra_code_projection_mirrors_numeric_cell_contract(self):
        self.assertEqual(_meddra_code_cell("10012735"), "10012735")
        self.assertEqual(_meddra_code_cell(10012735), "10012735")
        self.assertEqual(_meddra_code_cell(float(10**18)), "1000000000000000000")
        self.assertIsNone(_meddra_code_cell(10012735.7))
        self.assertIsNone(_meddra_code_cell(float("nan")))
        self.assertIsNone(_meddra_code_cell(None))

    def test_num_annotation_uses_source_decimal_before_binary64_projection(self):
        sheets = {
            "ae.xpt": {
                1: {"A": "AEPTCD"},
                3: {"A": "Num"},
                5: {"A": Decimal("10028393.551000001")},
            }
        }
        item = {"level": "record", "row": 1, "table": "ae.xpt"}
        self.assertTrue(source_number_agrees(
            item, "AEPTCD", Decimal("10028393.551000001"),
            float(Decimal("10028393.551000001")), sheets, {"ae.xpt": [5]},
        ))
        self.assertFalse(source_number_agrees(
            item, "AEPTCD", Decimal("10028393.551"),
            float(Decimal("10028393.551000001")), sheets, {"ae.xpt": [5]},
        ))
        self.assertFalse(source_number_agrees(
            item, "AEPTCD", "not-a-number", 10028393.551, sheets, {"ae.xpt": [5]},
        ))

    def test_dummy_meddra_layout_indexes_codes_and_split_terms(self):
        files = tuple(str(path) for path in (DICTIONARIES / "meddra").iterdir() if path.is_file())
        parsed = _parse_meddra_files(files)
        self.assertIsNotNone(parsed)
        rows = parsed["term"]["exact"].get("Diarrhoea")
        self.assertTrue(rows)
        self.assertTrue(any(row["term_type"] == "LLT" for row in rows))
        self.assertTrue(parsed["code"]["exact"].get("10012735"))
        split_rows = parsed["term"]["exact"].get("Gastrointestinal disorders")
        self.assertTrue(split_rows or parsed["code"]["exact"].get("10017947"))

    def test_dummy_whodrug_layout_indexes_atc_levels_and_product_terms(self):
        files = tuple(str(path) for path in (DICTIONARIES / "whodrug").iterdir() if path.is_file())
        parsed = _parse_whodrug_files(files)
        self.assertIsNotNone(parsed)
        self.assertTrue(parsed["has_term_files"])
        self.assertTrue(parsed["code"]["exact"].get("B01AC"))
        self.assertTrue(parsed["term"]["exact"].get("Cetirizine"))
        self.assertTrue(parsed["term"]["exact"].get("NAPROXEN"))


if __name__ == "__main__":
    unittest.main()

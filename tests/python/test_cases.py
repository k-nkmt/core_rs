"""Check specification cases independently of documentation generation."""

import unittest

from case_runner import (
    direct_observed,
    expected_projection,
    observed,
    programmatic_observed,
    standalone_observed,
)
from cases import CASES
from cases.direct import DIRECT_CASES
from cases.operations import STANDALONE_CASES
from cases.programmatic import PROGRAMMATIC_CASES


class SpecificationCases(unittest.TestCase):
    def test_cases_match_expected(self):
        for case_id, case in CASES.items():
            with self.subTest(case=case_id):
                self.assertEqual(observed(case), expected_projection(case))

    def test_direct_cases_match_expected(self):
        for case_id, case in DIRECT_CASES.items():
            with self.subTest(case=case_id):
                self.assertEqual(direct_observed(case), case.expected)

    def test_programmatic_cases_match_expected(self):
        for case_id, case in PROGRAMMATIC_CASES.items():
            with self.subTest(case=case_id):
                self.assertEqual(
                    programmatic_observed(case), expected_projection(case.case)
                )

    def test_standalone_cases_match_expected(self):
        for case_id, case in STANDALONE_CASES.items():
            with self.subTest(case=case_id):
                self.assertEqual(standalone_observed(case), case.expected)

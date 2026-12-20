"""``core_rs.__version__`` exposes the installed package version."""

import unittest

import core_rs


class TestVersion(unittest.TestCase):
    def test_version_is_non_empty_string(self):
        self.assertIsInstance(core_rs.__version__, str)
        self.assertTrue(core_rs.__version__)


if __name__ == "__main__":
    unittest.main()

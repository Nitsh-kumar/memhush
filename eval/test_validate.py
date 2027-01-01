"""Exercise the FIND-01 validator CLI with disposable synthetic fixtures."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


EVAL = Path(__file__).resolve().parent


class GoldenSet(unittest.TestCase):
    def setUp(self):
        self.cases = [
            json.loads(line)
            for line in (EVAL / "golden.jsonl").read_text(encoding="utf-8").splitlines()
            if line.strip()
        ]

    def validate(self):
        with tempfile.TemporaryDirectory() as root:
            fixture = Path(root) / "eval" / "golden.jsonl"
            fixture.parent.mkdir()
            fixture.write_text(
                "".join(json.dumps(case) + "\n" for case in self.cases),
                encoding="utf-8",
            )
            return subprocess.run(
                [sys.executable, EVAL / "validate.py"],
                cwd=root, text=True, capture_output=True,
            )

    def test_frozen_examples_pass(self):
        result = self.validate()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("20 positive, 10 negative", result.stdout)

    def test_duplicate_query_across_positive_and_negative_cases(self):
        self.cases[-1]["query"] = self.cases[0]["query"]
        result = self.validate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("duplicate query", result.stderr)

    def test_missing_or_empty_distractors(self):
        for value in (None, [], [""], "text"):
            with self.subTest(value=value):
                if value is None:
                    del self.cases[0]["distractors"]
                else:
                    self.cases[0]["distractors"] = value
                result = self.validate()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("invalid distractors", result.stderr)

    def test_invalid_expected_fact(self):
        for value in (True, " ", "fact-02", "fact-99", None):
            with self.subTest(value=value):
                self.cases[0]["expect"] = value
                result = self.validate()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("invalid expected result", result.stderr)

    def test_no_match_requires_explicit_null(self):
        del self.cases[-1]["expect"]
        result = self.validate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("invalid expected result", result.stderr)

    def test_invalid_fact_text(self):
        for index, value in ((0, " "), (0, None), (-1, "unexpected fact")):
            with self.subTest(index=index, value=value):
                case = self.cases[index]
                original = case["fact_text"]
                case["fact_text"] = value
                result = self.validate()
                case["fact_text"] = original
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("invalid fact text", result.stderr)

    def test_missing_positive(self):
        self.cases.pop(0)
        result = self.validate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("want 20 positive", result.stderr)

    def test_missing_negative(self):
        self.cases.pop()
        result = self.validate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("want 10 negative", result.stderr)

    def test_repeated_case_cannot_substitute_another_expected_fact(self):
        self.cases[0]["id"] = self.cases[1]["id"]
        self.cases[0]["expect"] = self.cases[1]["expect"]
        result = self.validate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("invalid case ID", result.stderr)

    def test_unknown_case_with_matching_expect(self):
        self.cases[0].update(id="pos-99", expect="fact-99")
        result = self.validate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("invalid case ID", result.stderr)

from hashlib import sha256
from pathlib import Path
import unittest
from fleet import Task, validate


class Planning(unittest.TestCase):
    def setUp(self):
        self.tasks = {key: Task(Path(key), "ready-for-agent", []) for key in ("a", "b", "a/sub")}

    def test_siblings(self):
        validate(self.tasks, ["a", "b"])

    def test_overlap(self):
        for selected in (["a", "a/sub"], ["a/sub", "a"], ["a", "a"]):
            with self.assertRaises(ValueError):
                validate(self.tasks, selected)

    def test_dependency(self):
        self.tasks["b"].needs = ["a"]
        with self.assertRaises(ValueError):
            validate(self.tasks, ["b"])
        self.tasks["a"].status = "verified"
        validate(self.tasks, ["b"])


class RetrievalFixtures(unittest.TestCase):
    def test_find_01_frozen_inputs(self):
        fixture = Path(__file__).resolve().parents[2] / "eval" / "golden.jsonl"
        self.assertEqual(
            sha256(fixture.read_bytes()).hexdigest(),
            "6614b0d89a7463e9a732a377ef578575f760689a5e0d0b52ad18dc6558d12702",
            "FIND-01 evaluation inputs changed. Review the fixture before recalibrating.",
        )

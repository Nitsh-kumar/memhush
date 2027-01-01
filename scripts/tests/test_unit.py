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

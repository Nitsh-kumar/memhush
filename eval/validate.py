#!/usr/bin/env python3
"""Validate the frozen golden set format. The engine does not run it yet;
FIND-01 owns the 18/20 top-five + 10/10 empty-answer thresholds."""
import json
from pathlib import Path
import sys


cases = [
    json.loads(line)
    for line in Path("eval/golden.jsonl").read_text(encoding="utf-8").splitlines()
    if line.strip()
]
# Each frozen positive names its matching fact. Each negative expects null.
remaining = {f"pos-{n:02}": f"fact-{n:02}" for n in range(1, 21)}
remaining.update({f"neg-{n:02}": None for n in range(1, 11)})
queries = set()
for case in cases:
    query = case.get("query")
    if not isinstance(query, str) or not query.strip():
        sys.exit("missing query")
    normalized = query.strip().casefold()
    if normalized in queries:
        sys.exit("duplicate query")
    queries.add(normalized)

    distractors = case.get("distractors")
    if not isinstance(distractors, list) or not distractors or not all(
        isinstance(item, str) and item.strip() for item in distractors
    ):
        sys.exit("invalid distractors")

    case_id = case.get("id")
    if not isinstance(case_id, str) or case_id not in remaining:
        sys.exit("invalid case ID")
    expected = remaining.pop(case_id)
    if "expect" not in case or case["expect"] != expected:
        sys.exit("invalid expected result")
    fact = case.get("fact_text")
    if expected is not None and (not isinstance(fact, str) or not fact.strip()):
        sys.exit("invalid fact text")
    if expected is None and fact is not None:
        sys.exit("invalid fact text")

positives = sum(case["expect"] is not None for case in cases)
negatives = len(cases) - positives
if positives != 20:
    sys.exit(f"want 20 positive cases, got {positives}")
if negatives != 10:
    sys.exit(f"want 10 negative cases, got {negatives}")
print(f"golden set OK: {positives} positive, {negatives} negative")

#!/usr/bin/env python3
"""Validate the frozen golden set format. The engine does not run it yet;
FIND-01 owns the 18/20 top-five + 10/10 empty-answer thresholds."""
import json, pathlib, sys
cases = [json.loads(l) for l in pathlib.Path("eval/golden.jsonl").read_text().splitlines() if l.strip()]
pos = [c for c in cases if c.get("expect")]; neg = [c for c in cases if not c.get("expect")]
assert len(pos) == 20, f"want 20 positive cases, got {len(pos)}"
assert len(neg) == 10, f"want 10 negative cases, got {len(neg)}"
assert all(c.get("query") and c.get("distractors") for c in cases), "every case needs query + distractors"
print(f"golden set OK: {len(pos)} positive, {len(neg)} negative")
sys.exit(0)

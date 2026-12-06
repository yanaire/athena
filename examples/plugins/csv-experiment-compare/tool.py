#!/usr/bin/env python3
"""Compare means of identically named numeric metrics in two experiment tables."""
import csv
import io
import json
import math
import statistics
import sys


def metric_means(text):
    reader = csv.reader(io.StringIO(text), strict=True)
    names = next(reader, [])
    if not names or not all(n.strip() for n in names) or len(set(names)) != len(names):
        raise ValueError("expected unique metric headers")
    columns = {name: [] for name in names}
    for row in reader:
        if len(row) != len(names):
            raise ValueError("ragged experiment")
        for name, cell in zip(names, row):
            value = float(cell)
            if not math.isfinite(value):
                raise ValueError("non-finite observation")
            columns[name].append(value)
    return {name: statistics.fmean(col) for name, col in columns.items()}


def execute(tool, args):
    if tool != "compare":
        raise ValueError("unknown tool")
    baseline = metric_means(args["baseline_csv"])
    candidate = metric_means(args["candidate_csv"])
    lower = set(args.get("lower_is_better", []))
    if baseline.keys() != candidate.keys() or not lower.issubset(baseline):
        raise ValueError("mismatched metric names")
    metrics = []
    for name, base in baseline.items():
        delta = candidate[name] - base
        tolerance = abs(base) * args.get("tolerance_percent", 0) / 100
        regression = (delta if name in lower else -delta) > tolerance
        metric = {"name": name, "baseline": base, "candidate": candidate[name], "delta": delta,
                  "classification": "regression" if regression else "pass"}
        if base:
            metric["percent_change"] = 100 * delta / abs(base)
        metrics.append(metric)
    return {"metrics": metrics, "regressions": sum(m["classification"] == "regression" for m in metrics)}


if __name__ == "__main__":
    print(json.dumps(execute("compare", json.load(sys.stdin)), allow_nan=False))

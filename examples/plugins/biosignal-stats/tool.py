#!/usr/bin/env python3
"""Descriptive statistics for evenly sampled numeric channel recordings."""
import csv
import io
import json
import math
import statistics
import sys


def from_csv(text):
    reader = csv.reader(io.StringIO(text), strict=True)
    names = next(reader, [])
    if not names or len(names) > 64 or len(set(names)) != len(names) or not all(n.strip() for n in names):
        raise ValueError("expected a unique name for each channel")
    columns = [{"name": n, "samples": []} for n in names]
    for row in reader:
        if len(row) != len(columns):
            raise ValueError("ragged recording")
        for column, cell in zip(columns, row):
            column["samples"].append(float(cell))
    return columns


def rms(samples):
    return math.sqrt(statistics.fmean(x * x for x in samples))


def execute(tool, args):
    if tool != "summarize" or ("csv" in args) == ("channels" in args):
        raise ValueError("supply one recording")
    channels = from_csv(args["csv"]) if "csv" in args else args["channels"]
    if len({c["name"] for c in channels}) != len(channels):
        raise ValueError("duplicate channel")
    output = []
    for channel in channels:
        samples = channel["samples"]
        if len(samples) < 2 or not all(math.isfinite(x) for x in samples):
            raise ValueError("expected at least two finite samples per channel")
        signal = rms(samples)
        if "noise_rms" in args:
            noise = args["noise_rms"]
        else:
            noise = rms([b - a for a, b in zip(samples, samples[1:])]) / math.sqrt(2)
        entry = {"name": channel["name"], "samples": len(samples), "mean": statistics.fmean(samples),
                 "std": statistics.pstdev(samples), "rms": signal, "peak_to_peak": max(samples) - min(samples),
                 "noise_rms": noise}
        if noise > 0 and signal > 0:
            entry.update(snr_status="finite", snr_db=20 * (math.log10(signal) - math.log10(noise)))
        else:
            entry["snr_status"] = "zero_signal" if not signal else "zero_noise"
        output.append(entry)
    return {"channels": output, "noise_method": "reference_rms" if "noise_rms" in args else "first_difference_estimate"}


if __name__ == "__main__":
    print(json.dumps(execute("summarize", json.load(sys.stdin)), allow_nan=False))

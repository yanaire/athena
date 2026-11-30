"""Shared local CSV, FFT and numerical verification helpers."""
import csv
import math
from pathlib import Path

import numpy as np


def check(metric, actual, expected, tolerance):
    return {"metric": metric, "actual": float(actual), "expected": float(expected),
            "absoluteTolerance": float(tolerance)}


def spectrum(signal, sampling_hz):
    from scipy.fft import rfft, rfftfreq

    samples = len(signal)
    centered = signal - np.mean(signal)
    transform = rfft(centered)
    hz = rfftfreq(samples, d=1 / sampling_hz)
    magnitude = np.abs(transform)
    if np.max(magnitude[1:]) == 0:
        raise ValueError("frequency undefined for a constant channel")
    peak = hz[1 + np.argmax(magnitude[1:])]
    weights = np.full(len(hz), 2)
    weights[0] = 1
    if samples % 2 == 0:
        weights[-1] = 1
    energy = math.fsum(float(x)**2 for x in centered)
    check_energy = check("Parseval signal energy", np.sum(weights * magnitude**2) / samples, energy,
                         max(1e-12, energy * 1e-10))
    amplitude = weights * magnitude / samples
    return hz, amplitude, float(peak), check_energy


def channel(parameters):
    p = parameters
    start, end = int(p["startSample"]), int(p["endSample"])
    if end - start < 16:
        raise ValueError("sample range must have 16 or more samples")
    with Path("input").open(newline="", encoding="utf-8-sig") as file:
        reader = csv.reader(file)
        names = next(reader)
        if len(names) > 128 or len(names) != len(set(names)):
            raise ValueError("invalid channel names")
        index = names.index(p["column"])
        selected = []
        for i, row in enumerate(reader):
            if i == end:
                break
            if len(row) != len(names):
                raise ValueError("invalid row")
            if i >= start:
                value = float(row[index])
                if not math.isfinite(value) or abs(value) > 1e9:
                    raise ValueError("invalid sample")
                selected.append(value)
    if len(selected) != end - start:
        raise ValueError("selected samples exceed the data")
    return np.asarray(selected, dtype=float)



#!/usr/bin/env python3
"""First-order low-pass response across the capacitor of a series RC circuit."""
import json
import math
import sys


def response(hz, tau):
    ratio = 2 * math.pi * hz * tau
    amplitude = 1 / math.hypot(1, ratio)
    return {"frequency_hz": hz, "gain": amplitude, "gain_db": 20 * math.log10(amplitude),
            "phase_deg": -math.degrees(math.atan(ratio))}


def execute(tool, args):
    if tool != "analyze":
        raise ValueError("unknown tool")
    tau = args["resistance_ohm"] * args["capacitance_f"]
    cutoff = 1 / (2 * math.pi * tau)
    half_power = response(cutoff, tau)
    return {"cutoff_hz": cutoff, "time_constant_s": tau,
            "points": [response(hz, tau) for hz in args.get("frequencies_hz", [cutoff / 10, cutoff, cutoff * 10])],
            "verification": {"half_power_error": abs(half_power["gain"] ** 2 - 0.5),
                             "cutoff_phase_error_deg": abs(half_power["phase_deg"] + 45)}}


if __name__ == "__main__":
    print(json.dumps(execute("analyze", json.load(sys.stdin)), allow_nan=False))

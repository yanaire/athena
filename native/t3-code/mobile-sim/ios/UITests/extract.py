#!/usr/bin/env python3
"""Export this run's three screen attachments, never previous artifact names."""
import hashlib
import json
import math
from pathlib import Path
import struct
import sys


STAGES = ("01-home", "02-thread", "03-return")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def extract(summary, attachments, output):
    require(summary["passedTests"] == 1 and summary["failedTests"] == 0
            and summary["skippedTests"] == 0 and summary["totalTestCount"] == 1
            and summary.get("expectedFailures", 0) == 0,
            "wanted exactly one executed, passing test")
    # xcresulttool filenames can include UUIDs. Match the original bytes by
    # digest instead of taking the first screenshot from a directory listing.
    screens, traces = {}, {}
    for asset in attachments.rglob("*"):
        if not asset.is_file() or asset.is_symlink() or asset.stat().st_size > 32 << 20:
            continue
        data = asset.read_bytes()
        if data.startswith(b"\x89PNG\r\n\x1a\n"):
            screens[hashlib.sha256(data).hexdigest()] = asset
            continue
        if len(data) > 65_536 or not data.startswith(b"{"):
            continue
        try:
            entry = json.loads(data)
        except (UnicodeError, ValueError):
            continue
        if not isinstance(entry, dict) or entry.get("kind") != "t3-navigation-v1":
            continue
        name = entry["stage"]
        require(name in STAGES and name not in traces, "duplicate or unexpected observation")
        traces[name] = entry
    require(len(traces) == 3, "three trace attachments required")
    initial = traces[STAGES[0]]["draw"]
    require(initial["pid"] > 0 and initial["visit"], "missing process or visit")
    require(initial["width"] == 393 and initial["height"] == 852 and initial["scale"] == 3
            and initial["pixelsX"] == 1179 and initial["pixelsY"] == 2556
            and initial["left"] == 0 and initial["right"] == 0
            and 40 <= initial["top"] <= 80 and 15 <= initial["bottom"] <= 55,
            "expected the portrait iPhone 16 display and safe area")
    last_frame, last_time = 0, 0
    observed = []
    keys = ("pid", "visit", "width", "height", "scale", "top", "left", "bottom",
            "right", "pixelsX", "pixelsY")
    for step, name in enumerate(STAGES):
        event = traces[name]
        draw = event["draw"]
        require(all(initial[k] == draw[k] for k in keys), "app restarted or layout changed")
        require(draw["frame"] > last_frame and draw["scene"] == (1, 2, 1)[step]
                and event["matches"] == 2 and event["mask"] == 0, "unverified screen")
        require(draw["ups"] == draw["downs"] == step and draw["cancels"] == 0
                and draw["downScene"] == step, "unexpected touch lifecycle")
        x, y = ((0, 0), (196.5, draw["top"]+96), (28, draw["top"]+29))[step]
        require(event["tapX"] == x and event["tapY"] == y, "wrong test coordinate")
        for phase in ("down", "up"):
            require(abs(draw[phase+"X"]-x) <= 1 and abs(draw[phase+"Y"]-y) <= 1,
                    "unexpected UIKit coordinate")
        require(math.isfinite(event["observedTime"])
                and last_time <= event["tapTime"] < event["observedTime"]
                and (step != 0 or event["tapTime"] == 0), "invalid observation order")
        last_frame, last_time = draw["frame"], event["observedTime"]
        image = screens.get(event["screenSHA256"])
        require(image is not None, "screenshot missing or altered")
        geometry = event["png"]
        width = geometry["headerW"]
        require(width in (1178, 1179) and width == geometry["decodedW"]
                and geometry["headerH"] == geometry["decodedH"] == 2556
                and geometry["exifOrientation"] in (0, 1), "invalid PNG decode or orientation")
        left = geometry["leftTrim"]
        anchor = 61 if draw["scene"] == 1 else 69
        require((width == 1179 and left == geometry["anchorX"] == 0)
                or (width == 1178 and left in (0, 1) and geometry["anchorX"] == anchor-left),
                "invalid single-column registration")
        data = image.read_bytes()
        require(len(data) >= 33 and data[8:16] == b"\x00\x00\x00\x0dIHDR"
                and struct.unpack(">II", data[16:24]) == (width, 2556)
                and data.endswith(b"\x00\x00\x00\x00IEND\xaeB\x60\x82"), "wrong PNG geometry or end")
        observed.append((event, data))
    require(all(observed[i][1] != observed[1][1] for i in (0, 2)),
            "the thread image must be different from both home images")

    for event, data in observed:
        with (output / (event["stage"]+".png")).open("xb") as destination:
            destination.write(data)
    with (output / "navigation.json").open("x", encoding="utf-8") as destination:
        json.dump([event for event, _ in observed], destination, indent=2, allow_nan=False)
        destination.write("\n")


if __name__ == "__main__":
    summary_path, asset_dir, output_dir = map(Path, sys.argv[1:])
    extract(json.loads(summary_path.read_bytes()), asset_dir, output_dir)
    print("Verified one UI test, two external taps, three stable displayed scenes (1 -> 2 -> 1).")

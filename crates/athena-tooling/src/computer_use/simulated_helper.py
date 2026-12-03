"""Ubuntu protocol fixture. The sole effect is incrementing an in-memory counter."""
import hashlib
import json
import sys
import time

MAX_FRAME_BYTES = 1 << 20
scope = {"pid": int(sys.argv[1]), "window": int(sys.argv[2]), "title": "Safe Test App"}


def require(condition):
    if not condition:
        raise ValueError("invalid helper frame")


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs))
    return obj


def uint(value):
    return type(value) is int and 0 <= value < 2**32


def clean(value):
    return (isinstance(value, str) and bool(value) and
            all(ord(c) >= 32 and not 127 <= ord(c) <= 159 and
                not 0xD800 <= ord(c) <= 0xDFFF for c in value))


def validate_action(action):
    if action == "Focus":
        return
    require(type(action) is dict and len(action) == 1)
    kind, value = next(iter(action.items()))
    if kind == "Click":
        require(type(value) is dict and value.keys() == {"x", "y"} and all(map(uint, value.values())))
    elif kind == "Scroll":
        require(type(value) is dict and value.keys() == {"dx", "dy"} and
                all(type(i) is int and -2**31 <= i < 2**31 for i in value.values()))
    elif kind == "KeyChord":
        require(type(value) is list and value and all(map(clean, value)))
    elif kind == "TypeText":
        require(clean(value))
    else:
        raise ValueError("unknown action")


def capture(count):
    label = f"Events {count}"
    return {"scope": scope, "width": 64, "height": 32, "scale": 1, "origin": [0, 0],
            "sha256": hashlib.sha256(label.encode()).hexdigest(), "truncated": False,
            "nodes": [{"id": 1, "role": "button", "label": label, "actionable": True,
                       "bounds": [0, 0, 64, 32]}]}


def recipient(action):
    if isinstance(action, dict) and "Click" in action:
        point = action["Click"]
        if point["x"] >= 64 or point["y"] >= 32:
            return None
    return (1, "Ordinary", count)


count = 0
last_id = 0
pending = None
while frame := sys.stdin.buffer.readline(MAX_FRAME_BYTES):
    require(frame.endswith(b"\n") and all(b >= 32 and b != 127 for b in frame[:-1]))
    message = json.loads(frame.decode("utf-8"), object_pairs_hook=unique)
    require(message.keys() == {"version", "id", "request"} and uint(message["version"]) and message["version"] == 1)
    seq, request = message["id"], message["request"]
    require(uint(seq) and seq == last_id + 1)
    last_id = seq
    previous, pending = pending, None
    op = request["op"]
    reply = {"op": op}
    if op in ("discover", "observe"):
        require(request.keys() == {"op"})
        if op == "discover":
            reply["scope"] = scope
        else:
            reply["capture"] = capture(count)
    elif op in ("resolve", "dispatch"):
        fields = {"op", "action"} if op == "resolve" else {"op", "action", "target"}
        require(request.keys() == fields)
        action = request["action"]
        validate_action(action)
        current = recipient(action)
        if op == "resolve" and current:
            pending = (seq, action, current, time.monotonic())
            reply.update(capture=capture(count), index=0, risk=current[1], unobscured=True)
        elif op == "dispatch":
            target = request["target"]
            require(uint(target) and target > 0 and target + 1 == seq)
            if not previous or not current or previous[:3] != (target, action, current):
                reply = {"op": "error", "code": "ElementChanged"}
            elif time.monotonic() - previous[3] >= 2:
                reply = {"op": "error", "code": "StaleObservation"}
            else:
                count += 1
        else:
            reply = {"op": "error", "code": "ElementChanged"}
    else:
        raise ValueError("unknown operation")
    data = json.dumps({"version": 1, "id": seq, "response": reply}, separators=(",", ":")).encode() + b"\n"
    require(len(data) <= MAX_FRAME_BYTES)
    sys.stdout.buffer.write(data)

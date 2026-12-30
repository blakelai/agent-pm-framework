"""Check a real pm plan result and exercise invalid inputs in memory only."""

from copy import deepcopy
import json
from pathlib import Path
import sys

from greenfield import analyze


def check(forecast, source):
    result = analyze(forecast, source)
    for mutation in (
        "missing iteration",
        "zero capacity",
        "invented effort",
        "late end",
        "duplicate role",
        "empty caps",
    ):
        altered = deepcopy(forecast)
        match mutation:
            case "missing iteration":
                altered["periods"].pop()
            case "zero capacity":
                altered["caps"][0]["capacity"] = 0
            case "invented effort":
                altered["caps"][0]["effort"] = 1
            case "late end":
                altered["periods"][-1]["end"] = "2027-06-30"
            case "duplicate role":
                altered["caps"][0] = altered["caps"][1]
            case "empty caps":
                altered["caps"].clear()
        try:
            analyze(altered, source)
        except AssertionError:
            continue
        raise ValueError(f"Accepted invalid control {mutation}")
    return result


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Enable assertions")
    source = (
        Path(__file__).resolve().parents[1]
        / "participant/greenfield/Inbox/G3-規劃資源.md"
    )
    print(json.dumps(check(json.load(sys.stdin)["forecast"], source), indent=2))

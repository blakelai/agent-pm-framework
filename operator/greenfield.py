"""Independent operator checks and range analysis using the G3 fixture."""

from pathlib import Path
import re
import hashlib


def analyze(forecast, source: Path):
    assert forecast["as_of"] == "2027-03-01"
    assert not forecast["items"] and not forecast["messages"]
    periods = forecast["periods"]
    assert [(p["sprint"], p["start"], p["end"]) for p in periods] == [
        (1, "2027-03-02", "2027-03-31"),
        (2, "2027-04-01", "2027-04-30"),
        (3, "2027-05-01", "2027-05-31"),
        (4, "2027-06-01", "2027-06-28"),
    ]
    caps = forecast["caps"]
    assert len(caps) == 12 and all(c["effort"] == 0 and not c["items"] for c in caps)
    capacity = {(c["sprint"], c["role"]): round(c["capacity"], 2) for c in caps}
    assert capacity == {
        (i, role): round(days * factor, 2)
        for i, days in enumerate([20, 19, 21, 19], 1)
        for role, factor in [("開發", 1.02), ("測試", 0.34), ("產品分析", 0.34)]
    }
    line = source.read_text().splitlines()[4]
    ranges = [(int(lo), int(hi)) for lo, hi in re.findall(r"(\d+)～(\d+)", line)]
    assert ranges == [(12, 18), (18, 26), (10, 16), (8, 14), (8, 15)]
    low, high = map(sum, zip(*ranges))
    windows = []
    cumulative = 0
    for p in periods:
        cumulative = round(cumulative + capacity[p["sprint"], "開發"], 2)
        windows.append(
            dict(
                through=p["end"],
                dev_capacity=cumulative,
                low_gap=max(0, round(low - cumulative, 2)),
                high_gap=max(0, round(high - cumulative, 2)),
            )
        )
    assert cumulative == 80.58 and windows[-1]["high_gap"] == 8.42
    return dict(
        source_sha256=hashlib.sha256(source.read_bytes()).hexdigest(),
        line=5,
        development_ranges=ranges,
        development_total=[low, high],
        cumulative=windows,
        qa_effort=None,
        analysis_effort=None,
        committed_handoff=None,
    )

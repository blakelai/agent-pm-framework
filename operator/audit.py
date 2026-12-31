"""Check the saved outputs outside the provider. Publish only synthetic evidence."""

from collections import Counter
import hashlib
import json
import sqlite3
import subprocess
from contextlib import closing

import preflight
import greenfield


def sha(text):
    return hashlib.sha256(text.encode()).hexdigest()


def properties(text):
    return {
        k: json.loads(v)
        for k, v in (
            line.split(": ", 1) for line in text.split("---\n", 2)[1].splitlines()
        )
    }


def coverage(result, count):
    (row,) = result["coverage"]
    assert row["requirement"] == "REQ-PRINT"
    assert not row["passed_runs"]
    assert row["design_freshness"]["TC-PRINT"]["status"] == "current"
    assert row["acceptance_criteria"] == {
        item: {f"AC-{i:02}": ["TC-PRINT"] for i in range(1, count + 1)}
        for item in ("PBI-DEV", "PBI-QA")
    }
    return row


def publication_receipt(run, public):
    uri = (run.v / ".pm-agent/runtime.sqlite3").as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db:
        rows = db.execute(
            "SELECT result FROM ledger WHERE session=? "
            "AND name='propose_decision' AND status='completed'",
            (run.session,),
        )
        (receipt,) = (
            r for (raw,) in rows if (r := json.loads(raw)).get("document") == public["document"]
        )
    projected = dict(receipt)
    assert projected.pop("answer_refs")
    projected["historical_open_count"] = len(projected.pop("unresolved_questions"))
    assert public == projected
    return receipt


def check_adoption(run, report):
    raw = subprocess.check_output(
        [run.binary, "--vault", run.v, "chat", "--json", "--session", run.session, "--inspect"],
        cwd=run.out, env=run.env, timeout=60, text=True,
    )
    rows = json.loads(raw.strip().splitlines()[-1])["clarification_receipts"]
    assert Counter(r["question"] for r in rows) == Counter(run.paths.values())
    receipts = [e["receipt"] for e in report["events"] if "receipt" in e]
    published = {r["document"]["path"]: r for r in receipts if r["status"] == "published"}
    saved = {r["document"]["path"]: r for r in receipts if r["status"] == "saved"}
    docs = {d["path"]: d for d in report["documents"]}
    assert {r["answer_path"] for r in rows if r["state"] == "published"} == set(published)
    for row in rows:
        question = row["question"]
        if question == run.paths.get("privacy"):
            assert row["state"] == "unresolved"
            continue
        assert row["state"] == "published"
        assert row["question_sha256"] == preflight.digest(run.v / question)
        answer = row["answer_path"]
        assert row["answer_sha256"] == preflight.digest(run.v / answer)
        targets = published[answer]["affected_documents"]
        assert targets and Counter(a["path"] for a in row["adoption"]) == Counter(targets)
        for adoption in row["adoption"]:
            path = adoption["path"]
            assert adoption["state"] == "reflected" and adoption["cited"]
            assert adoption["sha256"] == saved[path]["sha256"] == preflight.digest(run.v / path)
            review = adoption["review"]
            assert review["kind"] == "automated_model_review"
            assert review["packet_sha256"] == saved[path]["grounding_review"]["packet_sha256"]
            (unit,) = (u for u in docs[path]["assessment"] if u[0] == review["unit_id"])
            assert unit[1] == "supported" and row["question_id"] in unit[3]
            assert any(pin[0] == answer for pin in unit[2])
        report["questions"][question]["reflected"] = targets


def audit(run):
    brown = run.variant == "B-FULL"
    base = run.out
    raw = {}
    exits = {}
    for cmd in ["validate", "coverage", "trace", "plan"]:
        extra = ["REQ-PRINT" if brown else "BRD-CLASS"] if cmd == "trace" else []
        proc = subprocess.run(
            [run.binary, "--vault", run.v, "pm", cmd, *extra],
            cwd=base,
            env=run.env,
            capture_output=True,
            timeout=60,
        )
        (base / f"final-{cmd}.json").write_bytes(proc.stdout)
        (base / f"final-{cmd}.err").write_bytes(proc.stderr)
        exits[cmd] = proc.returncode
        raw[cmd] = json.loads(proc.stdout)
    assert exits == dict(validate=0, coverage=0, trace=0, plan=0), exits
    assert raw["validate"]["errors"] == 0
    setup = json.loads((base / "record.json").read_text())
    setup = json.loads(
        json.dumps(setup).replace(str(run.binary), "$PM").replace(str(base), "$OUT")
    )
    fixture = subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=preflight.ROOT, text=True
    ).strip()
    report = dict(
        framework=preflight.REVISION,
        fixture=fixture,
        setup=setup,
        variant=run.variant,
        protocol=run.protocol,
        session=run.session,
        model="fixture-model",
        transport="127.0.0.1",
        max_steps=128,
        requests=run.count,
        exits=exits,
        warnings=Counter(f["code"] for f in raw["validate"]["findings"]),
        trace_blockers=raw["trace"]["blockers"],
        events=[],
        documents=[],
        reports={k: preflight.digest(base / f"final-{k}.json") for k in raw},
    )
    docs = {}
    proposed = []
    review = None
    publications = []
    counts = Counter()
    coverage_rows = []
    pending = None
    for line in (base / "trace.jsonl").read_text().splitlines():
        row = json.loads(line)
        d = row["data"]
        n = row["request"]
        if row["event"] == "call" and d:
            counts[d[0]] += 1
            if d[0] == "propose_decision":
                proposed = d[1]["decisions"]
            if d[0] == "submit_grounding_review":
                packet = json.loads((base / f"request-{n:03}.json").read_text())
                messages = packet.get("input", packet.get("messages"))
                payload = json.loads(
                    next(m["content"] for m in messages if m["role"] == "user")
                )
                source = {s["source_id"]: s["path"] for s in payload["sources"]}
                review = [
                    [
                        a["unit_id"],
                        a["classification"],
                        [
                            [source[e["source_id"]], e["start_line"], e["end_line"]]
                            for e in a["evidence"]
                        ],
                        a.get("applies_decisions"),
                    ]
                    for a in d[1]["assessments"]
                ]
        if row["event"] == "interaction":
            pending = d["details"]
            preview = (pending.get("draft") or {}).get(
                "text", pending.get("preview", "")
            )
            report["events"].append(
                dict(
                    request=n,
                    interaction=d["id"],
                    kind=d["kind"],
                    preview_sha256=sha(preview) if preview else None,
                )
            )
        if row["event"] != "receipt":
            continue
        assert d["status"] in ("saved", "answered", "published", "completed", "ok")
        if d["status"] == "completed":
            assert d["result"]["exit_code"] == 0
            if "locator" in d["result"]:
                result = d["result"]
                pin = result["locator"]
                assert pin["sha256"] == preflight.digest(run.v / pin["path"])
                assert properties((run.v / pin["path"]).read_text())["id"] == result["id"]
                assert "evidence" not in report
                report["evidence"] = dict(id=result["id"], locator=pin)
            if "coverage" in d["result"]:
                coverage_rows.append(coverage(d["result"], 3 + len(coverage_rows)))
        if d["status"] in ("saved", "answered", "published"):
            assert pending
            report["events"].append(dict(request=n, receipt=d))
            if d["status"] == "saved":
                proof = pending["draft"]
                assert d["applied_preview"]["id"] == proof["id"]
                assert d["grounding_review"]["packet_sha256"] == proof["packet_sha256"]
                assert d["review"] == "supported"
                doc = d["document"]
                path = doc["path"]
                text = (base / "saved" / d["sha256"]).read_text()
                header = properties(text)
                assert sha(text) == d["sha256"] == doc["sha256"]
                assert (
                    header["doc_status"] == "draft"
                    and not header.get("owner")
                    and not header.get("sprint")
                )
                assert header["version"] == doc["version"] == (2 if path in docs else 1)
                docs[path] = text
                report["documents"].append(
                    dict(
                        path=path,
                        version=doc["version"],
                        assessment=review,
                        sha256=doc["sha256"],
                        body=text.split("---\n", 2)[2].strip(),
                    )
                )
                if doc["id"].startswith("BRD-"):
                    assert all(p in header["evidence_paths"] for p in publications)
                if doc["id"] in ("BRD-CLASS", "PLAN-CLASS"):
                    assert d["readiness"] == "partial"
                    (hold,) = header["pending_decisions"]
                    assert hold["question_sha256"] == preflight.digest(
                        run.v / run.paths["privacy"]
                    )
                    assert (len(publications) == 1) == (
                        doc["version"] == 2 or doc["id"] == "PLAN-CLASS"
                    )
                if doc["id"] == "TC-PRINT":
                    assert len(publications) == doc["version"]
                    assert all(
                        x in text
                        for x in ["未編號", "不得回填", "場地與時段不變", "BK-0138"]
                    )
                    assert ("舊單缺號可重印" in text) == (doc["version"] == 2)
            if d["status"] == "published":
                p = d["document"]["path"]
                # Outside the model, bind one durable receipt to the exact public projection.
                d = publication_receipt(run, d)
                publications.append(p)
                asset = (run.v / p).read_text()
                assert {k for item in proposed for k in item["answer_refs"]} == set(
                    d["answer_refs"]
                )
                assert all(item["conclusion"] in asset for item in proposed)
                assert len(d["answer_refs"]) == (1 if brown else 2)
                assert len(d["unresolved_questions"]) == (0 if brown else 1)
                if brown:
                    assert len(coverage_rows) == len(publications) - 1
                else:
                    assert run.paths["privacy"] in asset
                report["events"][-1]["asset_sha256"] = sha(asset)
            pending = None
    assert not pending
    assert len(publications) == (2 if brown else 1)
    assert (
        counts["submit_grounding_review"]
        == counts["write_draft"]
        == (14 if brown else 4)
    )
    report.update(calls=counts, tool_errors=0, cited={}, questions={})
    for k, p in run.paths.items():
        text = (run.v / p).read_text()
        state = properties(text)["workflow_status"]
        assert state == ("open" if k == "privacy" else "resolved")
        report["questions"][p] = dict(state=state, sha256=sha(text))
    check_adoption(run, report)
    for path, text in docs.items():
        assert preflight.digest(run.v / path) == sha(text)
        for pin in properties(text)["evidence_ranges"]:
            assert preflight.digest(run.v / pin["path"]) == pin["sha256"]
            report["cited"][pin["path"]] = pin["sha256"]
    forecast = raw["plan"]["forecast"]
    if brown:
        assert len(coverage_rows) == 2 and coverage_rows[-1] == coverage(
            raw["coverage"], 4
        )
        report.update(coverage=coverage_rows, forecast=forecast)
        assert {i["id"]: i["remaining"] for i in forecast["items"]} == {
            "PBI-DEV": 2,
            "PBI-QA": 1,
        }
        assert all(
            i["assignment_status"] == "estimated_unassigned"
            and i["delivery_status"] == "proposed"
            and i["sprint"] is None
            for i in forecast["items"]
        )
        assert all(not c["effort"] for c in forecast["caps"])
        cap = {
            (c["sprint"], c["role"]): round(c["capacity"], 2) for c in forecast["caps"]
        }
        assert (cap[1, "開發"], cap[2, "開發"], cap[3, "測試"]) == (1.2, 2.4, 1.6)
        plan = docs["09_Operations/PLAN-PRINT.md"]
        assert all(
            x in plan for x in ("缺 0.8", "建議 B", "迭代 C", "3.0 人日", "不保證")
        )
    else:
        assert (
            forecast
            == json.loads((base / "plan.json").read_text())["forecast"]
            == run.capacity
        )
        report["forecast"] = forecast
        report["range_analysis"] = greenfield.analyze(
            forecast, run.v / "01_Sources/Inbox/G3-規劃資源.md"
        )
        assert report["range_analysis"]["source_sha256"] in report["cited"].values()
        assert not raw["coverage"]["coverage"]
        assert len(docs) == 3 and report["trace_blockers"]
        plan = docs["09_Operations/PLAN-CLASS.md"]
        assert all(
            x in plan
            for x in (
                "五月底開發累計 61.20",
                "56–89",
                "80.58",
                "8.42",
                "測試與分析未估",
                "七至八月",
                "合成資料",
            )
        )
    report["gates"] = dict(
        setup="pass",
        evidence="pass",
        publication="pass",
        adoption="pass",
        conditional_plan="pass",
        validation="pass",
        design_coverage="pass" if brown else "not_run",
        native_capacity="pass",
        range_analysis="not_run" if brown else "pass",
        native_forecast="pass" if brown else "partial",
        product="not_run",
        uat="not_run",
        autonomous_model="not_run",
        independent_semantics="not_run",
    )
    assert not any(
        token in json.dumps(report)
        for token in ["/Users/", "/private/", "/tmp/", "Bearer "]
    )
    assert "evidence" in report
    return report

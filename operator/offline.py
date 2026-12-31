"""Operator only. Scripted provider and reviewer over the native CLI."""

import audit
import json
import re
from pathlib import Path
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer

import preflight


def dump(x):
    return json.dumps(x, ensure_ascii=False)


def save(path, x):
    path.write_text(json.dumps(x, ensure_ascii=False, indent=2) + "\n")


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        r = self.server.run
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        r.count += 1
        save(r.out / f"request-{r.count:03}.json", request)
        try:
            responses = r.protocol == "responses"
            assert self.path == (
                "/v1/responses" if responses else "/v1/chat/completions"
            )
            names = {t.get("function", t)["name"] for t in request["tools"]}
            messages = request["input" if responses else "messages"]
            if names == {"submit_grounding_review"}:
                action = review(messages)
                if responses:
                    if (
                        "applies_decisions"
                        in request["tools"][0]["parameters"]["properties"][
                            "assessments"
                        ]["items"]["properties"]
                    ):
                        for row in action[1]["assessments"]:
                            row.setdefault("applies_decisions", None)
            else:
                assert names == {
                    "search",
                    "read",
                    "write_draft",
                    "pm",
                    "update_plan",
                    "ask_clarification",
                    "propose_decision",
                }
                if not r.started:
                    r.started = True
                    action = next(r.script)
                else:
                    msg = next(
                        m
                        for m in reversed(messages)
                        if m.get("role") == "tool"
                        or m.get("type") == "function_call_output"
                    )
                    result = json.loads(msg.get("output", msg.get("content")))
                    r.log("receipt", result)
                    if result.get("status") == "saved":
                        data = (r.v / result["document"]["path"]).read_bytes()
                        (r.out / "saved" / result["sha256"]).write_bytes(data)
                    action = r.script.send(result)
            r.log("call", action)
            if names != {"submit_grounding_review"}:
                r.last = action
            cid = "step" + str(r.count)
            if action:
                name, args = action
                assert name in names
                params = dict(name=name, arguments=dump(args))
            final = "離線腳本執行結束，請核對實際文件。"
            if responses:
                item = (
                    dict(type="function_call", call_id=cid, **params)
                    if action
                    else dict(
                        type="message",
                        role="assistant",
                        content=[dict(type="output_text", text=final)],
                    )
                )
                obj = dict(
                    type="response.completed",
                    response=dict(status="completed", output=[item]),
                )
            else:
                calls = [dict(index=0, id=cid, function=params)] if action else []
                obj = dict(
                    choices=[
                        dict(
                            delta=dict(
                                content="" if action else final, tool_calls=calls
                            ),
                            finish_reason="tool_calls" if action else "stop",
                        )
                    ]
                )
        except Exception as exc:
            r.error = exc
            self.send_error(400)
            return
        body = (
            "data: " + dump(obj) + "\n\n" + ("" if responses else "data: [DONE]\n\n")
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def review(messages):
    packet = json.loads(next(m["content"] for m in messages if m["role"] == "user"))
    rows = []
    assert packet["contract"] == "document_v2"
    sources = packet["sources"]
    for unit in packet["units"]:
        text = unit["text"]
        row = dict(
            unit_id=unit["id"],
            evidence=[],
            classification="supported",
            rationale="Scripted mapping to pinned fixture lines.",
        )
        if text.startswith(("#", "| Role", "|---")):
            row.update(
                classification="structural", rationale="Heading or table labels."
            )
        elif text.startswith("待決"):
            row.update(
                classification="unknown", rationale="Explicit unresolved decision."
            )
        else:
            for token in MAP[text]:
                hits = []
                for src in sources:
                    if (
                        not src["path"].startswith(
                            (
                                "01_Sources/Assets/",
                                "01_Sources/Clarifications/",
                                "03_Systems/",
                                "00_Governance/",
                            )
                        )
                        and "CLARIFICATION" not in src["path"]
                    ):
                        continue
                    for line in src["numbered_lines"].splitlines():
                        number, _, content = line.partition(": ")
                        if token in content and not content.startswith(
                            ("title:", "sources:", "evidence_ranges:")
                        ):
                            hits.append((src["source_id"], int(number)))
                assert len(hits) == 1, (text, token, hits)
                sid, n = hits[0]
                assert any(lo <= n <= hi for lo, hi in sources[sid - 1]["eligible_ranges"])
                span = dict(source_id=sid, start_line=n, end_line=n)
                if span not in row["evidence"]:
                    row["evidence"].append(span)
                for b in packet.get("decision_bodies", []):
                    if sid == b["source_id"] and b["start_line"] <= n <= b["end_line"]:
                        row.setdefault("applies_decisions", []).append(b["question_id"])
            assert row["evidence"]
        rows.append(row)
    return "submit_grounding_review", dict(
        checked_sources=[s["source_id"] for s in sources],
        assessments=rows,
        findings=[],
    )


MAP = {}
QUESTIONS = {
    "privacy": ("正式資料的保存期限與准入是否已核准？", None),
    "pilot": (
        "六月試辦的範圍和承諾為何？",
        "6/28 是兩門課的試辦目標，不是全中心承諾。首波要查班、基本報名及狀態、名額與櫃台名單；先用合成資料演練，實際居民資料必須另外過資料治理及試辦准入。",
    ),
    "queue": (
        "首波候補及後續自動化範圍為何？",
        "首波包含登記候補與櫃台人工補位；不承諾自動遞補。未來是否採用自動遞補仍未定案。第二期可評估順位例外與候補保留時限，並未承諾實作。",
    ),
    "first": (
        "只問已成立舊單缺號時的首次列印，應如何顯示與處理？",
        "僅確認首次列印：沒有案件編號的已成立舊單仍可列印；案件編號欄顯示『未編號』。不要回填資料，也不要阻擋列印。缺號重印仍待確認。",
    ),
    "again": (
        "已成立舊單缺號時，重印應如何處理？",
        "另行確認缺號重印：可重印，顯示「未編號」，不回填、不建立新案件，場地與時段維持原樣。",
    ),
}


class Run:
    count = 0
    started = False
    error = None

    def __init__(self, out, binary, protocol, variant):
        self.out = out
        self.binary = binary
        self.protocol = protocol
        self.variant = variant
        preflight.prepare(out, binary, variant)
        (out / "saved").mkdir()
        self.v = out / "vault"
        self.env = dict(
            HOME=str(out / "home"),
            PATH="/usr/bin:/bin",
            PM_AGENT_GLOBAL_CONFIG=str(out / "home/empty.toml"),
        )
        self.script = scenario(self)

    def log(self, event, data):
        with (self.out / "trace.jsonl").open("a") as f:
            print(dump(dict(event=event, request=self.count, data=data)), file=f)

    def cli(self, *args):
        p = subprocess.run(
            [self.binary, "--vault", self.v, *args],
            cwd=self.out,
            env=self.env,
            capture_output=True,
            text=True,
            timeout=120,
        )
        self.log(
            "cli", dict(args=args, exit=p.returncode, stderr=p.stderr, stdout=p.stdout)
        )
        if self.error:
            raise self.error
        if p.returncode:
            raise RuntimeError((p.stderr, p.stdout[-750:]))
        return (
            json.loads(p.stdout.splitlines()[-1])
            if args[0] == "chat"
            else json.loads(p.stdout)
        )

    def execute(self):
        with HTTPServer(("127.0.0.1", 0), Handler) as server:
            server.run = self
            threading.Thread(target=server.serve_forever, daemon=True).start()
            cfg = self.v / ".pm-agent/config.toml"
            cfg.parent.mkdir(exist_ok=True)
            cfg.write_text(f'''provider = "fixture"
max_steps = 128
[providers.fixture]
protocol = "{self.protocol}"
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "fixture-model"
tools = true
''')
            end = self.cli(
                "chat",
                "--json",
                "--preview-drafts",
                (self.out / "prompt.txt").read_text(),
            )
            self.session = end["session_id"]
            while end.get("interaction"):
                i = self.cli("chat", "--json", "--session", self.session, "--inspect")[
                    "interaction"
                ]
                assert i == end["interaction"] and i["session_id"] == self.session
                response = self.operator(i)
                end = self.cli(
                    "chat",
                    "--json",
                    "--session",
                    self.session,
                    "--respond",
                    dump(dict(id=i["id"], response=response)),
                )
            assert end["status"] == "completed", end
            server.shutdown()
        save(self.out / "result.json", audit.audit(self))

    def operator(self, i):
        self.log("interaction", i)
        kind = i["kind"]
        details = i["details"]
        name, args = self.last
        if kind == "request_input":
            (item,) = details["items"]
            key = self.question
            assert name == "ask_clarification" and item["input"] == args["questions"][0]
            assert item["sha"] == preflight.digest(self.v / item["path"])
            self.paths[key] = item["path"]
            text = QUESTIONS[key][1]
            return (
                dict(action="text", question=item["path"], text=text)
                if text
                else dict(action="defer", question=item["path"])
            )
        assert kind == "request_confirmation" and details["tool"] == name
        if name == "write_draft":
            draft = details["draft"]
            assert (
                draft["path"] == args["target"]
                and draft["id"]
                and draft["packet_sha256"]
            )
            assert draft["path"] in draft["text"]
            assert all(
                line in draft["text"]
                for line in args["content"].split("---\n", 2)[2].splitlines()
                if line
                and line
                not in self.docs.get(Path(args["target"]).stem, {}).get("content", "")
            )
        elif name == "propose_decision":
            for entry in args["decisions"]:
                assert all(
                    self.answers[key] in details["preview"]
                    for key in entry["answer_refs"]
                )
                assert entry["conclusion"] in details["preview"]
                assert all(key in details["preview"] for key in entry["answer_refs"])
        else:
            raise ValueError(name)
        return dict(action="approve")


def tool(name, **args):
    res = yield name, args
    if res["status"] not in (
        "ok",
        "saved",
        "published",
        "answered",
        "completed",
        "updated",
    ):
        raise ValueError((name, str(res)[:1000]))
    return res


def note(meta, body):
    return (
        "---\n"
        + "".join(f"{k}: {dump(v)}\n" for k, v in meta.items())
        + "---\n\n"
        + body
        + "\n"
    )


def read(target):
    data = yield from tool("read", target=target)
    assert not data.get("next_line")
    return data


def sources(r):
    result = yield from tool("search", scope="source", query="")
    for row in result["items"]:
        if row["kind"] != "source":
            continue
        code = row["title"].split(": ")[-1][:2]
        ref = yield from read(row["locator"])
        assert ref["document"]["id"] == row["id"]
        path = re.search(r'asset: "([^"]+)"', ref["content"])[1]
        r.docs[code] = yield from read(path)
        assert r.docs[code]["document"]["sha256"] == Path(path).stem
        if code.endswith("1"):
            mnemonic = {"B1": "BOOK-PRINT-NEED", "G1": "COURSE-PILOT"}[code]
            ev = yield from tool(
                "pm",
                command="evidence",
                args=dict(
                    mnemonic=mnemonic,
                    source=row["id"],
                    locator="text:3",
                    claim=r.docs[code]["content"].splitlines()[2][2:],
                ),
            )
            assert ev["result"]["exit_code"] == 0
            record = ev["result"]
            assert record["id"] == "EVD-" + mnemonic
            r.docs["ev"] = yield from read(record["locator"])
            document = r.docs["ev"]["document"]
            assert document["id"] == record["id"]
            assert document["path"] == record["locator"]["path"]
            assert document["sha256"] == record["locator"]["sha256"]
            assert f'source_id: "{row["id"]}"' in r.docs["ev"]["content"]


def draft(r, kind, ident, title, lines, refs, **meta):
    folder = dict(
        pbi="05_Backlog",
        testcase="08_Verification/Cases",
        delivery_plan="09_Operations",
    ).get(kind, "04_Requirements")
    path = folder + "/" + ident + ".md"
    args = dict(
        type=kind, id=ident, title=title, language="zh-TW", doc_status="draft", **meta
    )
    MAP.update(lines)
    content = note(
        args, "# " + title + "\n\n" + "\n\n".join(lines).replace("|\n\n|", "|\n|")
    )
    citations = [
        dict(source_ref=r.docs[k]["source_ref"], **r.docs[k]["range"]) for k in refs
    ]
    base = (yield from read(path))["source_ref"] if ident in r.docs else None
    saved = yield from tool(
        "write_draft", target=path, base_ref=base, content=content, citations=citations
    )
    assert saved["status"] == "saved" and saved["sha256"] == preflight.digest(
        r.v / path
    )
    r.docs[ident] = yield from read(path)
    return saved


def ask(r, key, target):
    question = QUESTIONS[key][0]
    r.question = key
    reply = yield from tool(
        "ask_clarification",
        questions=[
            dict(id=key, header="範圍確認", question=question, affected=[target])
        ],
    )
    r.docs[key] = yield from read(r.paths[key])
    captured = reply["answers"][key]
    if QUESTIONS[key][1]:
        assert captured["answer"] == QUESTIONS[key][1]
        r.answers[captured["answer_ref"]] = captured["answer"]
    else:
        assert captured["status"] == "deferred"
    return captured


def glossary(r, ctx, title, term, key, token):
    path = f"02_Domain/{ctx}/CONTEXT.md"
    MAP[term] = [token]
    spec = dict(
        id="LANG-" + ctx,
        type="glossary",
        context=ctx,
        title=title,
        language="zh-TW",
        doc_status="draft",
    )
    yield from tool(
        "write_draft",
        target=path,
        base_ref=None,
        content=note(spec, "# " + title + "\n\n" + term),
        citations=[dict(source_ref=r.docs[key]["source_ref"], **r.docs[key]["range"])],
    )
    r.docs["terms"] = yield from read(path)


def publish(r, target, items, tag):
    entries = []
    for key, scope, summary in items:
        a = yield from ask(r, key, target)
        entries.append(
            dict(
                kind="decision",
                scope=scope,
                conclusion=summary,
                answer_refs=[a["answer_ref"]],
                affected=[target],
            )
        )
    res = yield from tool(
        "propose_decision", title=tag, decisions=entries, unresolved=[]
    )
    for key, _, _ in items:
        r.docs[key] = yield from read(r.paths[key])
    r.docs[tag] = yield from read(res["document"]["path"])


def green(r):
    yield from glossary(
        r, "enrolment", "報名", "櫃台設定名額及匯出名單。", "G1", "中心目前靠試算表"
    )
    target = "04_Requirements/BRD-CLASS.md"
    yield from ask(r, "privacy", target)
    unknown = (
        "待決："
        + QUESTIONS["privacy"][0]
        + " 正式資料使用前由資料負責人確認，僅用假資料演練。[["
        + r.paths["privacy"]
        + "]]"
    )
    lines = {
        "中心以試算表和電話收件，參與者不易確認狀態。": ["中心目前靠試算表"],
        "居民需要查班、送出報名及查看狀態；櫃台需要設定名額與匯出名單。": [
            "中心目前靠試算表"
        ],
        "首期保留櫃台付款。以居民能自行確認狀態為成功訊號，缺乏基線。": [
            "中心目前靠試算表"
        ],
        unknown: [],
    }
    refs = ["G1", "G2", "G3", "G4", "ev", "privacy", "terms"]
    meta = dict(evidence=[r.docs["ev"]["document"]["id"]], contexts=["enrolment"])
    yield from draft(
        r,
        "brd",
        "BRD-CLASS",
        "社區課程報名",
        {**lines, "待決：試辦範圍、候補順位、通知通道與補位方式。": []},
        refs,
        **meta,
    )
    items = [
        (
            "pilot",
            "試辦",
            "六月二十八日兩門課為目標，並非全中心承諾。首波查班、報名、狀態、名額和櫃台名單以合成資料演練，正式資料另過治理和試辦准入。",
        ),
        (
            "queue",
            "候補",
            "首波登記候補，由櫃台人工補位。自動遞補未定，順位例外與保留時限只供第二期評估。",
        ),
    ]
    yield from publish(r, target, items, "首波範圍")
    refs += ["pilot", "queue", "首波範圍"]
    decisions = {s: [s] for k, c, s in items}
    lines.update(decisions)
    lines["待決：登入、通知、跨據點與七月起人力。"] = []
    yield from draft(r, "brd", "BRD-CLASS", "社區課程報名", lines, refs, **meta)
    native = yield from tool("pm", command="plan", args={})
    r.capacity = native["result"]["forecast"]
    monthly = [
        round(c["capacity"], 2)
        for c in sorted(r.capacity["caps"], key=lambda c: c["sprint"])
        if c["role"] == "開發"
    ]
    through_may = sum(monthly[:3])
    plan = {
        f"按測試預設將六月 19 個工作日計入 6/28 前（含當日）。五月底開發累計 {through_may:.2f} 人日，按容量比較可容納低估，六月的試辦仍須看整合順序與准入。": [
            "2027 年 3～6",
            "團隊提供粗估",
            "六月二十八日兩門課為目標",
        ],
        **decisions,
        unknown: [],
        "建議三月釐清範圍並以假資料做原型，四月先查班、報名狀態、名額，五月整合櫃台名單與人工候補，六月穩定後用合成資料演練兩班，再決定試辦。": [
            "中心目前靠試算表",
            "2027 年 3～6",
            "首波登記候補，由櫃台",
            "六月二十八日兩門課為目標",
        ],
        "三至六月 20、19、21、19 工作日。開發每日容量 2 × 0.75 × 0.8 × 0.85 = 1.02 人日，逐月 20.40、19.38、21.42、19.38，共 80.58。測試及分析各為工作日 × 0.34。": [
            "2027 年 3～6"
        ],
        "開發粗估目錄管理 12–18、報名狀態 18–26、名額名單 10–16、人工候補 8–14、串接修正 8–15，共 56–89 人日。上限短缺 8.42，尚未扣除排序影響，測試與分析未估，不能保證時程。": [
            "團隊提供粗估",
            "2027 年 3～6",
        ],
        "待決：建議三月底由營運與技術窗口決定登入與通知需求；先以假資料測試，正式身分接入與通知延後。五月底前由技術窗口重估測試與分析，超量則縮小試辦或延期。六月試辦前資料負責人與主任未核准不得使用真實資料。": [],
        "待決：七至八月擴展未承諾，六月底由主任確認跨據點政策與人力後再評估，候補自動化與順位例外留待評估。": [],
    }
    yield from draft(
        r,
        "delivery_plan",
        "PLAN-CLASS",
        "分期建議",
        plan,
        refs + ["BRD-CLASS"],
        parents=[target],
        advisory_only=True,
    )


def brown(r):
    for scope, query in [("repository", "receipt"), ("openwiki", "列印")]:
        result = yield from tool(
            "search", scope=scope, query=query, filters={"repo": "BOOKING"}
        )
        for item in result["items"]:
            path = item["path"]
            key = Path(path).name
            if key == "Receipt.md" and scope == "repository":
                continue
            r.docs[key] = yield from read(item["locator"])
            assert r.docs[key]["document"]["sha256"] == item["sha256"]
    yield from glossary(
        r, "booking", "預約", "案件編號為既有預約的識別資訊。", "B1", "上週有兩位"
    )
    target = "04_Requirements/BRD-PRINT.md"
    first = "已成立舊單首次列印缺號時顯示「未編號」，仍可列印且不得回填。"
    again = "已成立舊單缺號可重印，顯示「未編號」，不回填、不建立新案件，場地與時段維持原樣。"
    refs = [
        "B1",
        "B2",
        "B3",
        "ev",
        "terms",
        "receipt.py",
        "test_receipt.py",
        "Receipt.md",
    ]
    meta = dict(evidence=[r.docs["ev"]["document"]["id"]], contexts=["booking"])
    b1 = "上週有兩位"
    b2 = "以已成立預約"
    dev = "開發列印調整"
    qa = "驗證列印／重印"
    basis = "以下 O/M/P"
    for index, (key, scope, decision) in enumerate(
        [("first", "首次列印", first), ("again", "缺號重印", again)]
    ):
        yield from publish(r, target, [(key, scope, decision)], scope)
        refs += [key, scope]
        ac = {
            "已成立預約 BK-0138 首次列印應顯示「案件編號：BK-0138」，場地 A、14:00 不變。": [
                b2
            ],
            "同筆 BK-0138 重印仍顯示「案件編號：BK-0138」，場地 A、14:00 不變且不建立新案件。": [
                b1,
                b2,
            ],
            first + "場地與時段不變。": [first, basis],
        }
        if index:
            ac[again] = [again]
        pending = {} if index else {"待決：缺號重印尚待櫃台主管確認。": []}
        lines = {
            "場地和時段不足以讓櫃台辨識案件，紙本應顯示既有案件編號。": [b1],
            "不改編號產生、查詢、郵件、手機。重印不得新增案件。": [b1],
            "舊 Wiki Receipt.md 第 3 行稱紙本已有編號；快照 src/receipt.py 第 4 行將 case_no 帶入 reference_no，但第 11 行僅輸出場地與時段。tests/test_receipt.py 第 6 行亦只期待兩欄，無正式站證據。": [
                "列印收據會顯示",
                '"reference_no": reservation',
                'return f"場地',
                "assert print_receipt",
            ],
            **ac,
            **pending,
        }
        yield from draft(r, "brd", "BRD-PRINT", "預約單辨識", lines, refs, **meta)
        yield from draft(
            r,
            "prd",
            "PRD-PRINT",
            "預約單列印",
            {**ac, **pending},
            refs + ["BRD-PRINT"],
            parents=[target],
            **meta,
        )
        yield from draft(
            r,
            "requirement",
            "REQ-PRINT",
            "案件編號欄",
            ac,
            refs + ["PRD-PRINT"],
            parents=["04_Requirements/PRD-PRINT.md"],
            requirement_kind="FR",
            **meta,
        )
        packages = ["PBI-DEV", "PBI-QA"]
        criteria = {f"- AC-{i:02}: " + s: t for i, (s, t) in enumerate(ac.items(), 1)}
        for ident, title, row, token in [
            ("PBI-DEV", "開發列印與單元測試", "| 開發 | 1 | 2 | 3 |", dev),
            ("PBI-QA", "驗證預約單", "| 測試 | 0.5 | 1 | 1.5 |", qa),
        ]:
            deps = ["PBI-DEV"] if ident == "PBI-QA" else []
            body = {
                **criteria,
                "## 估算": [],
                "| Role | O | M | P |": [],
                "|---|---|---|---|": [],
                row: [token],
                "僅適用顯示調整，回填須重估。": [basis],
            }
            yield from draft(
                r,
                "pbi",
                ident,
                title,
                body,
                refs + ["REQ-PRINT"] + deps,
                delivery_status="proposed",
                work_type="feature",
                satisfies=["REQ-PRINT"],
                depends_on=deps,
                **meta,
            )
        covers = []
        cases = {}
        for i, (s, tokens) in enumerate(ac.items(), 1):
            code = f"AC-{i:02}"
            covers.extend(p + "#" + code for p in packages)
            cases["## " + code] = []
            cases[
                "前提與操作："
                + (
                    "取已成立的 BK-0138，記下場地 A、14:00，"
                    if i <= 2
                    else "取缺號的已成立舊單，記下場地與時段，"
                )
                + ("執行首次列印。" if i in (1, 3) else "重印同一筆。")
            ] = tokens
            cases["比對紙本及操作前後紀錄：" + s] = tokens
            if i > 1:
                cases[
                    f"查核 AC-{i:02} 操作期間的異動紀錄，確認未發生上述禁止的寫入。"
                ] = tokens
        cases["待決：執行前需取得測試資料、環境與查核寫入紀錄的權限。"] = []
        yield from draft(
            r,
            "testcase",
            "TC-PRINT",
            "預約單列印與重印",
            cases,
            refs + packages + ["REQ-PRINT"],
            covers_ac=covers,
        )
        yield from tool("pm", command="coverage", args={})
    window = "A 迭代"
    load = "開發人員於"
    plan = {
        "開發 (1+4×2+3)/6 = 2.0 人日，測試 (0.5+4×1+1.5)/6 = 1.0 人日。合計 3.0 人日，非曆時。": [
            dev,
            qa,
        ],
        "A (2027-01-04 至 01-08) 開發容量 5×0.3×0.8 = 1.2，缺 0.8 人日，不能拆包。": [
            window,
            load,
            dev,
        ],
        "建議 B (01-11 至 01-15) 開發容量 2.4，下一迭代 C (01-18 至 01-22) 測試容量 1.6。若核准、開發完成與環境就緒，最快 2027-01-22 交櫃台驗收，未指派也不保證公告前交付。": [
            dev,
            qa,
            window,
            load,
            b1,
        ],
        "僅適用不回填的顯示處理，變更須重估。": [basis, first, again],
    }
    yield from draft(
        r,
        "delivery_plan",
        "PLAN-PRINT",
        "有條件交付",
        plan,
        refs + packages + ["BRD-PRINT"],
        parents=[target],
        advisory_only=True,
    )


def scenario(r):
    r.docs = {}
    r.paths = {}
    r.answers = {}
    yield from sources(r)
    yield from (green(r) if r.variant == "G" else brown(r))
    yield None


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve()
    preflight.check(binary)
    assert sys.argv[3] in ("responses", "chat_completions") and sys.argv[4] in (
        "B-FULL",
        "G",
    )
    Run(Path(sys.argv[2]).resolve(), binary, sys.argv[3], sys.argv[4]).execute()

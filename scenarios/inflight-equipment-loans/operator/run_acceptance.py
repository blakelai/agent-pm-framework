#!/usr/bin/env python3
"""Operated, isolated synthetic acceptance. Requires Python 3.10+ and the pinned native pm-agent."""
import argparse
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import threading

PACKAGE=Path(__file__).resolve().parents[1]
P=PACKAGE/"participant"
BRD="04_Requirements/BRD/BRD-LOAN.md"
PRD="04_Requirements/PRD/PRD-LOAN.md"
REQ=["04_Requirements/Items/REQ-HOLD.md","04_Requirements/Items/REQ-HANDOFF.md"]
PBI=["05_Backlog/PBI-HOLD.md","05_Backlog/PBI-HANDOFF.md"]
TC=["08_Verification/Cases/TC-HOLD.md","08_Verification/Cases/TC-HANDOFF.md"]
SYS="03_Systems/Analysis/SYS-LOAN.md"
GLOSS="02_Domain/loans/CONTEXT.md"
PROJ="00_Governance/Project.md"
BASE="00_Governance/Baselines/BASE-LOAN-V1"
ISSUE="07_Decisions/ISSUE-EXPIRY-BOUNDARY.md"
BASE_CLAIMS=["預留的器材可保留 24 小時；超過期限未取件，櫃台取消預留。","同一件器材不得在同一時間交付給兩張借用單。"]
CHANGE_CLAIMS=["自下一批新預留起，保留期間從 24 小時改為 48 小時。","已建立的預留沿用原到期時間；不能補改歷史或讓已取消的預留復活。","仍禁止同一件器材重複交付。提醒通知與付款不在本次範圍。"]
def sha(v):
    return sha256(v).hexdigest()
def ds(p):
    return sha(p.read_bytes()) if p.exists() else None
def ident(p):
    return Path(p).stem
def wik(p):
    return "[["+p.removesuffix(".md")+"]]"
def note(meta,body):
    return "---\n"+"".join(k+": "+json.dumps(v,ensure_ascii=False,separators=(",",":"),sort_keys=True)+"\n" for k,v in meta.items())+"---\n\n"+body.strip()+"\n"
def parse(path):
    _, fm, body=path.read_text(encoding="utf-8").split("---",2)
    return {k:json.loads(v) for k,v in (line.split(": ",1) for line in fm.strip().splitlines())},body.strip()
def put(root,p,meta,body):
    x=root/p; x.parent.mkdir(parents=True,exist_ok=True)
    x.write_text(note(meta,body),encoding="utf-8")
def edit(root,p,**update):
    m,b=parse(root/p); m.update(update); put(root,p,m,b)
def controlled(id_,kind,title,evidence,**fields):
    return dict(id=id_,type=kind,title=title,language="zh-TW",owner="合成櫃台組",
                contexts=["loans"],evidence=[wik(evidence)],doc_status="draft",version=1,**fields)
def document(root,p,kind,title,body,**kw):
    put(root,p,dict(type=kind,id=ident(p),title=title,language="zh-TW",**kw),body)
def savereq(root,p,title,body,evidence,parent):
    put(root,p,controlled(ident(p),"requirement",title,evidence,parents=[wik(parent)],requirement_kind="FR"),body)
def pbi_fields(parent,req,work="feature",**fields):
    return dict(type="pbi",title=fields.pop("title","器材借用工作"),language="zh-TW",
                contexts=["loans"],owner="合成工程組",doc_status="draft",delivery_status="proposed",
                work_type=work,parents=[wik(parent)] if parent else [],satisfies=[wik(req)] if req else [],
                sprint=None,depends_on=[],**fields)

class Suite:
    def __init__(self,binary,work):
        self.binary=binary
        self.work=work
        self.env=os.environ.copy()
        self.env.update(PM_AGENT_GLOBAL_CONFIG=str(work/"no-global-grants.toml"),
                        XDG_CONFIG_HOME=str(work/"config"), PYTHONDONTWRITEBYTECODE="1")
        self.result={"framework_ref":"8e7c18e978a16c0d54769fcd4f80400f5f0907e9",
                     "mode":"operator-driven native CLI; scripted loopback Chat; no live model or production UAT",
                     "cases":{}}
    def run(self,v,*args,check=True):
        p=subprocess.run([str(self.binary),"--vault",str(v),*args],
                         cwd=v.parent,text=True,capture_output=True,env=self.env,timeout=90)
        if check and p.returncode:
            raise RuntimeError(f"{args}: {p.returncode}: {p.stdout} {p.stderr}")
        return p
    def pm(self,v,*args,check=True):
        return self.run(v,"pm",*args,check=check)
    def j(self,v,*args,check=True):
        p=self.pm(v,*args,check=check)
        try:return json.loads(p.stdout)
        except json.JSONDecodeError: raise RuntimeError(f"{args}: {p.returncode}: {p.stdout} {p.stderr}")
    def source(self,v,name,id_):
        data=(P/name).read_bytes(); dg=sha(data)
        self.pm(v,"ingest",str(P/name))
        sid="SRC-"+dg[:16]; p="01_Sources/Evidence/"+id_+".md"
        self.pm(v,"evidence","--id",id_,"--claim",(P/name).read_text().splitlines()[0].lstrip("# "),"--source",sid,"--locator","text")
        # Explicit historical seed fixture mark, not auth or model-produced review.
        source=f"01_Sources/Notes/{sid}.md"
        edit(v,source,review_status="verified")
        edit(v,p,workflow_status="verified")
        return p, f"01_Sources/Assets/{dg}.md"
    def validate(self,v):
        return self.j(v,"validate",check=False)
    def seed(self):
        v=self.work/"seed"
        self.run(v,"vault","init")
        self.pm(v,"settings","--document-language","zh-TW")
        edit(v,"00_Governance/Settings.md",clarification_mode="delivery-focused")
        document(v,PROJ,"project","里民中心器材借用", "# 里民中心器材借用\n\n一期範圍：逾期取消、避免重複交付。原分析與草案已完成。",owner="合成櫃台組",workflow_status="draft")
        ev,raw=self.source(v,"base-evidence.md","EVD-LOAN-BASE")
        put(v,GLOSS,dict(id="LANG-LOAN",type="glossary",title="器材借用語境",language="zh-TW",context="loans",doc_status="approved",version=1),
            "# 器材借用語境\n\n**預留**:\n在到期前為一張借用單保留一件器材。 ^term-reservation")
        repo=self.work/"synthetic-repo"; shutil.copytree(P/"repo",repo)
        self.pm(v,"repo-add","--id","library-loan","--path",str(repo),"--wiki","openwiki","--code-root","src")
        self.pm(v,"sync","--repo","library-loan")
        evcode="01_Sources/Evidence/EVD-LOAN-CODE.md"
        self.pm(v,"evidence","--id","EVD-LOAN-CODE","--claim","預留與交付的現行程式","--repo","library-loan","--path","src/reservation.py","--start","2","--end","12")
        self.pm(v,"evidence","--id","EVD-LOAN-WIKI","--claim","Wiki 的既有交付時限","--repo","library-loan","--path","openwiki/Loan.md","--start","3","--end","5")
        document(v,SYS,"system_analysis","一期現況分析","# 一期現況分析\n\nreserve 產出到期時間；checkout 以 active 記錄設備。",contexts=["loans"],evidence=[wik(evcode)],workflow_status="draft")
        put(v,BRD,controlled(ident(BRD),"brd","器材借用業務",ev),"# 器材借用業務\n\n"+"\n".join(BASE_CLAIMS))
        put(v,PRD,controlled(ident(PRD),"prd","器材借用規格",ev,parents=[wik(BRD)]),"# 器材借用規格\n\n"+"\n".join(BASE_CLAIMS))
        for i,(rq,pb,tc) in enumerate(zip(REQ,PBI,TC)):
            savereq(v,rq,["保留期限","防重複交付"][i],"# 可檢驗規則\n\n"+BASE_CLAIMS[i],ev,PRD)
            fields=pbi_fields(PRD,rq,title=["逾時取消","防重複交付"][i]); fields["id"]=ident(pb)
            put(v,pb,fields,"# 交付工作\n\n- AC-01: "+BASE_CLAIMS[i])
            document(v,tc,"testcase","驗收設計","# 驗收設計\n\n"+BASE_CLAIMS[i],requirements=[wik(rq)],
                     covers_ac=[ident(pb)+"#AC-01"],workflow_status="draft")
        other="05_Backlog/PBI-INVENTORY-SPIKE.md"
        issue="07_Decisions/QUESTION-INVENTORY.md"
        document(v,issue,"question","盤點訪談","# 無關盤點問題\n\n盤點要保存多久？",workflow_status="open",owner="合成盤點組")
        otherfields=pbi_fields(None,None,"spike",title="無關盤點研究",origins=[wik(issue)],
                               research_question="每週盤點頻率？",timebox_days=1); otherfields["id"]=ident(other)
        put(v,other,otherfields,"# 無關盤點研究\n\n- AC-01: 列出至少兩種盤點頻率的差異。")
        iargs=sum((["--include",id_] for id_ in [ident(BRD),ident(PRD),*map(ident,REQ),"LANG-LOAN"]),[])
        self.pm(v,"baseline","--id","BASE-LOAN-V1",*iargs)
        document(v,"07_Decisions/DEC-LOAN-V1.md","decision","合成一期基線簽核",
          "# 合成簽核\n\n本記錄只供測試，不代表實際決策。",decision_type="baseline_approval",
          baseline_id="BASE-LOAN-V1",baseline_sha256=ds(v/BASE/"manifest.json"),workflow_status="accepted",
          decided_by="合成審查者",decided_at="2026-12-01T09:00:00+08:00",decision_evidence=[wik(PROJ)])
        for p in [GLOSS,BRD,PRD,*REQ]:
            edit(v,p,doc_status="approved",baseline_id="BASE-LOAN-V1")
        for p in PBI:
            edit(v,p,delivery_status="in_progress",ready_by="合成工程組",ready_at="2026-12-02",
                 baseline_id="BASE-LOAN-V1",readiness_evidence=[wik(PROJ)])
        baseline=self.validate(v)
        assert baseline["errors"]==0,[x for x in baseline["findings"] if x["level"]=="ERROR"]
        self.result["seed_validation"]={k:baseline[k] for k in ["errors","warnings"]}
        return v,repo,raw
    def case(self,v,name):
        target=self.work/name
        shutil.copytree(v,target)
        return target
    def current(self,v):
        return {ident(p):ds(v/p) for p in [BRD,PRD,*REQ,*PBI,"05_Backlog/PBI-INVENTORY-SPIKE.md"]}
    def done(self,v,repo,index,run=True):
        """Operator-side Markdown edit. Native validation, not a TUI save, is the tested gate."""
        tc=TC[index]; pb=PBI[index]
        if run:
            one_case=["test_24_hour_hold_and_after_expiration","test_duplicate_checkout"][index]
            proc=subprocess.run(["python3","-m","unittest","test_reservation.ExistingScope."+one_case],
                                cwd=repo,text=True,capture_output=True,env=self.env)
            assert proc.returncode==0,proc.stderr
            output=f"09_Operations/RUN-OBS-{index}.md"
            document(v,output,"Reference","Synthetic run output","# Test execution in synthetic repository\n\n"+proc.stdout+proc.stderr)
            path=f"08_Verification/TR-LOAN-{index}.md"
            token=self.j(v,"fingerprint",ident(REQ[index]),"--baseline","BASE-LOAN-V1")["fingerprint"]
            document(v,path,"test_run","合成程式測試結果","# 合成程式測試結果\n\n測試運行於測試資料包，非產品 UAT。",cases=[wik(tc)],
                         requirement_versions=[token],result="passed",executed_at="2026-12-03T10:00:00+08:00",
                         executed_by="fixture runner",environment="isolated synthetic fixture",
                         build=ds(repo/"src/reservation.py")[:12],evidence=[wik(output)],simulation=False)
            acceptance=[wik(path)]
        else:
            acceptance=[wik(PROJ)]
        edit(v,pb,delivery_status="done",acceptance_evidence=acceptance,dod_evidence=[wik(PROJ)])
    def completion(self,v,repo):
        a=self.case(v,"a-completion")
        bad=self.case(v,"a-no-passing-evidence")
        self.done(bad,repo,0,run=False)
        badresult=self.validate(bad)
        badcodes=[x["code"] for x in badresult["findings"] if x["level"]=="ERROR"]
        assert "DONE_TEST_RESULTS" in badcodes,badresult
        snapshots=[]
        initial=self.current(a)
        for n in range(3):
            if n:self.done(a,repo,n-1)
            val=self.validate(a); cov=self.j(a,"coverage"); status=self.j(a,"status")
            assert val["errors"]==0,val
            rows={r["requirement"]:r for r in cov["coverage"]}
            hashes=self.current(a)
            assert all(hashes[k]==initial[k] for k in ["BRD-LOAN","PRD-LOAN","REQ-HOLD","REQ-HANDOFF","PBI-INVENTORY-SPIKE"])
            assert sum("Work incomplete" in row["gaps"] for row in rows.values())==(2-n),rows
            assert all(not row["releases"] for row in rows.values())
            snapshots.append(dict(phase=n,coverage=rows,counts=status.get("counts"),upstream_hashes={k:hashes[k] for k in ["BRD-LOAN","PRD-LOAN"]}))
        return a,dict(outcome="requirement_progress_observed_no_upstream_status_write",steps=snapshots,negative=badcodes)
    def chat(self,v,p,content,citations,quotes,prompt,apply=True):
        d=v/p; before=ds(d); source_set=list(dict.fromkeys(citations))
        candidate=dict(path=p,expected_hash=before,content=content,
                       citations=[dict(path=s,sha256=ds(v/s)) for s in source_set])
        body=content.split("---",2)[2].strip()
        units=[line.strip() for line in body.splitlines() if line.strip()]
        rows=[]
        for i,line in enumerate(units,1):
            if line.startswith("#"):rows.append(dict(unit_id=i,classification="structural",rationale="Heading",evidence=[])); continue
            source,quote=quotes.get(line,quotes.get("*",(source_set[0],None)))
            if quote is None: quote=next(l for l in (v/source).read_text().splitlines() if l and not l.startswith("#"))
            assert quote in (v/source).read_text(),(source,quote)
            rows.append(dict(unit_id=i,classification="supported",rationale="Fixture assertion backed by captured source; scripted contract only",evidence=[dict(path=source,quote=quote)]))
        review=dict(decision="supported",checked_sources=source_set,assessments=rows,findings=[],question="",body="")
        state={"count":0,"review":0,"outcomes":[]}
        def calls(*x):
            return {"tool_calls":[{"index":0,"id":"fixture-"+x[0],"type":"function","function":{"name":x[1],"arguments":json.dumps(x[2],ensure_ascii=False)}}]}
        class Handler(BaseHTTPRequestHandler):
            def do_POST(self):
                req=json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                state["count"]+=1
                for msg in req.get("messages",[]):
                    if msg.get("role")=="tool" and str(msg.get("content","")) not in state["outcomes"]:
                        state["outcomes"].append(str(msg.get("content","")))
                toolnames=[t.get("function",{}).get("name") for t in req.get("tools",[])]
                if "submit_grounding_review" in toolnames:
                    state["review"]+=1; data=calls("review","submit_grounding_review",review)
                elif state["count"]==1:
                    data=calls("draft","write_draft",candidate)
                else:
                    data={"content":"Fixture probe complete."}
                item={"id":"fixture","object":"chat.completion.chunk","choices":[{"index":0,
                      "delta":{"role":"assistant",**data},"finish_reason":"tool_calls" if "tool_calls" in data else "stop"}]}
                payload=("data: "+json.dumps(item,ensure_ascii=False)+"\n\ndata: [DONE]\n\n").encode()
                self.send_response(200);self.send_header("Content-Type","text/event-stream")
                self.send_header("Content-Length",str(len(payload)));self.end_headers();self.wfile.write(payload)
            def log_message(self,*a): pass
        srv=ThreadingHTTPServer(("127.0.0.1",0),Handler)
        worker=threading.Thread(target=srv.serve_forever,daemon=True);worker.start()
        cfg=self.work/"controlled-provider.toml"
        cfg.write_text('provider = "fixture"\n[providers.fixture]\nprotocol="chat_completions"\nbase_url="http://127.0.0.1:'+str(srv.server_port)+'/v1"\nmodel="local-scripted-fixture"\nrequest_usage=false\ntools=true\n')
        def run(*args):return self.run(v,"--config",str(cfg),"chat","--json",*args,check=False)
        def assert_expected():
            expected={k:json.loads(value) for k,value in (line.split(": ",1) for line in content.split("---",2)[1].strip().splitlines())}
            expected.update(evidence_paths=source_set,sources=[dict(resource=s,sha256=ds(v/s)) for s in source_set])
            meta,actual_body=parse(d)
            assert meta==expected and actual_body==body,(p,meta,expected,actual_body,body)
            assert ds(d) in [sha(note(expected,body).encode()),sha(note(dict(sorted(expected.items())),body).encode())],(p,"not exact normalized candidate bytes")
        try:
            r=run(prompt); lines=[json.loads(x) for x in r.stdout.splitlines()] if r.stdout.strip() else []
            final=next((x for x in reversed(lines) if x.get("type")=="turn.finished"),{})
            marker=final.get("pending") or {}
            details=" ".join(filter(None,[final.get("diagnostic"),r.stderr.strip()]))
            applied=None; stale=None
            if marker.get("kind")=="draft_review":
                assert ds(d)==before,(p,"preview wrote")
                if apply:
                    token=marker["preview_id"]
                    invalid=run("--session",final["session_id"],"--apply-draft",token+"-wrong")
                    assert ds(d)==before and invalid.returncode!=0
                    p_result=run("--session",final["session_id"],"--apply-draft",token)
                    assert p_result.returncode==0 and ds(d)!=before,(p,p_result.stdout,p_result.stderr)
                    assert_expected()
                    applied=True; stale=True
            elif ds(d)!=before:
                assert_expected()
                applied=True
            return dict(path=p,before=before,after=ds(d),cli_exit=r.returncode,saved=bool(applied),reviewed=state["review"],
                        confirmation=marker.get("kind"),wrong_token_rejected=stale,
                        diagnostic=details,tool_outcomes=state["outcomes"],events=[dict(type=x.get("type"),status=x.get("status"),diagnostic=x.get("diagnostic"),exit_code=x.get("exit_code")) for x in lines if x.get("type") in ("tool.updated","turn.finished")])
        finally:
            srv.shutdown();srv.server_close();worker.join(3)
    def change(self,completion,baseraw):
        approval=self.case(completion,"b-pinned-negative")
        ch=self.case(completion,"b-change")
        ev,raw=self.source(ch,"change-request.md","EVD-LOAN-CHANGE")
        ev2,raw2=self.source(approval,"change-request.md","EVD-LOAN-CHANGE")
        affected=self.j(ch,"impact","BRD-LOAN")
        def update(v,p,source,apply=True):
            m,_=parse(v/p);m.update(doc_status="draft",baseline_id=None,version=2,evidence=[wik(ev),wik("01_Sources/Evidence/EVD-LOAN-BASE.md")])
            draft=note(m,"# 修訂草案\n\n"+"\n".join(CHANGE_CLAIMS))
            sources=[source]; detail={line:(source,line) for line in CHANGE_CLAIMS}
            if p==PRD: sources.append(BRD)
            return self.chat(v,p,draft,sources,detail,"依變更來源修訂既有 "+ident(p),apply=apply)
        negative=update(approval,PRD,raw2,apply=False)
        assert negative["after"]==negative["before"],negative
        frozen=self.current(ch)
        captures={str(p.relative_to(ch)):ds(p) for p in (ch/BASE).rglob("*") if p.is_file()}
        # The active reviewed records are opened as a new versioned unpinned draft by an operator,
        # as the normal model writer cannot mutate the historical approval.
        for target in [BRD,PRD]:edit(ch,target,doc_status="draft",baseline_id=None,version=2)
        writes=[update(ch,BRD,raw),update(ch,PRD,raw)]
        rq="04_Requirements/Items/REQ-HOLD-48H.md"
        body="# 新預留適用\n\n"+CHANGE_CLAIMS[0]+"\n"+CHANGE_CLAIMS[1]
        if all(x["saved"] for x in writes):
            draft=note(controlled(ident(rq),"requirement","新預留的保留時限",ev,parents=[wik(PRD)],requirement_kind="FR"),body)
            writes.append(self.chat(ch,rq,draft,[PRD,BRD,raw],{line:(raw,line) for line in CHANGE_CLAIMS},"建立變更的原子需求"))
        if len(writes)==3 and writes[-1]["saved"]:
            pb="05_Backlog/PBI-HOLD-48H.md"
            fs=pbi_fields(PRD,rq,title="新預留採 48 小時");fs["id"]=ident(pb)
            a1="- AC-01: "+CHANGE_CLAIMS[0]; a2="- AC-02: "+CHANGE_CLAIMS[1]
            draft=note(fs,"# 變更新規\n\n"+a1+"\n"+a2)
            writes.append(self.chat(ch,pb,draft,[rq,PRD,BRD,raw],{a1:(raw,CHANGE_CLAIMS[0]),a2:(raw,CHANGE_CLAIMS[1])},"新增需求變更的 Backlog"))
        document(ch,"07_Decisions/Changes/CHG-HOLD-48H.md","change","保留時限變更","# 保留時限變更\n\n已記錄影響，等待正式決策。",
                 workflow_schema="delivery-v1",workflow_status="draft",owner="合成櫃台組",
                 affected_records=[wik(BRD),wik(PRD),wik(REQ[0]),wik(PBI[0])],impact_evidence=[wik(ev)])
        assert all(ds(ch/path)==d for path,d in captures.items())
        assert all(self.current(ch)[ident(p)]==frozen[ident(p)] for p in PBI)
        return dict(outcome="observed" if len(writes)==4 and all(r["saved"] for r in writes) else "blocked",
                    operator_staged_versioned_draft=True,initial_impact=affected,pinned_negative=negative,
                    native_writes=writes,immutable_baseline_files=captures,old_pbis_unchanged=True,validation=self.validate(ch))
    def engineer(self,v,kind):
        ch=self.case(v,"c-"+kind)
        name="enhancement-request.md" if kind=="enhancement" else "bug-report.md"
        ev,raw=self.source(ch,name,"EVD-"+kind.upper())
        text_lines=[x for x in (P/name).read_text().splitlines() if x and not x.startswith("#")]
        mode="enabler" if kind=="enhancement" else "bug"
        code="01_Sources/Evidence/EVD-LOAN-CODE.md"
        wiki="01_Sources/Evidence/EVD-LOAN-WIKI.md"
        code_text=(ch/code).read_text()
        wiki_text=(ch/wiki).read_text()
        code_quote=next(l for l in code_text.splitlines() if ("return {" in l and "invalid_time" in l) or (mode=="bug" and "now > expires_at" in l))
        if mode=="bug":
            code_quote=next(l for l in code_text.splitlines() if "now > expires_at" in l)
        wiki_quote=next(l for l in wiki_text.splitlines() if "到期瞬間" in l)
        origin="03_Systems/Analysis/SYS-"+kind.upper()+".md"
        claims=["目前預留失敗分支僅回傳 invalid_time，尚未寫入關聯 ID。" if mode=="enabler" else "程式只在 now > expires_at 時拒絕逾期交付。"]
        if mode=="bug":claims.append("Wiki 指定到期瞬間（含）就應拒絕交付。")
        scope_probe=["python3","-c","import json; from src.reservation import reserve,checkout; print(json.dumps({'boundary_checkout': checkout(set(),'asset',24,24), 'early_checkout': checkout(set(),'asset',23,24), 'invalid_time': reserve(-1,'fixture')}))"]
        execution=json.loads(subprocess.check_output(scope_probe,cwd=self.work/"synthetic-repo",env=self.env,text=True))
        assert execution=={"boundary_checkout":True,"early_checkout":True,"invalid_time":{"error":"invalid_time"}}
        doc=note(dict(type="system_analysis",id=ident(origin),title="工程現況分析",language="zh-TW",
                      contexts=["loans"],evidence=[wik(ev),wik(code),wik(wiki)],doc_status="draft",workflow_status="draft"),
                 "# 工程系統分析\n\n"+"\n".join(claims))
        quote_map={claims[0]:(code,code_quote)}
        if len(claims)>1:quote_map[claims[1]]=(wiki,wiki_quote)
        created=self.chat(ch,origin,doc,[raw,code,wiki],quote_map,"分析程式與 Wiki："+name)
        ungrounded="04_Requirements/PRD/PRD-"+kind.upper()+".md"
        prd=note(controlled(ident(ungrounded),"prd","工程請求",ev,parents=[]),"# 工程直接 PRD\n\n"+"\n".join(text_lines))
        V=self.case(ch,"c-"+kind+"-direct-prd")
        test=self.chat(V,ungrounded,prd,[raw,origin,code,wiki],{line:(raw,line) for line in text_lines},"建立沒有 BRD parent 的工程 PRD")
        if test["saved"]:
            val=self.validate(V)
        else:
            W=self.case(ch,"c-"+kind+"-explicit-invalid")
            (W/ungrounded).write_text(prd,encoding="utf-8")
            val=self.validate(W)
        assert any(x["code"]=="TRACEABILITY" and "Missing upstream brd" in x["message"] for x in val["findings"]),val
        issue_created=None
        if mode=="bug":
            issue=note(dict(type="issue",id=ident(ISSUE),title="到期邊界錯誤",language="zh-TW",owner="合成工程組",
                            evidence=[wik(ev),wik(code),wik(wiki)],doc_status="draft",workflow_status="open"),
                       "# 工程缺陷紀錄\n\n"+"\n".join(text_lines))
            issue_created=self.chat(ch,ISSUE,issue,[origin,raw,code,wiki],{line:(raw,line) for line in text_lines},"記錄實際工程缺陷："+name)
        target="05_Backlog/PBI-"+kind.upper()+".md"
        upstream=ISSUE if mode=="bug" else origin
        fields=pbi_fields(None,None,mode,origins=[wik(upstream)],title="工程 Backlog");fields["id"]=ident(target)
        line="- AC-01: "+text_lines[-1].removeprefix("驗收：")
        child=None
        if created["saved"] and (issue_created is None or issue_created["saved"]):
            child=self.chat(ch,target,note(fields,"# 工程 Backlog\n\n"+line),list(dict.fromkeys([upstream,origin,raw,code,wiki])),
                            {line:(raw,text_lines[-1])},"由已記錄的工程來源拆 proposed backlog")
        return dict(outcome="direct_prd_saved_but_invalid" if test["saved"] else "direct_prd_blocked",
                    observed_synthetic_runtime=execution,direct_prd=test,direct_validation=val,
                    system_analysis=created,issue=issue_created,proposed_backlog=child,validation=self.validate(ch))

def main():
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--pm-agent",type=Path,required=True)
    ap.add_argument("--work",type=Path,help="Optional new directory for disposable copies and results")
    ap.add_argument("--out",type=Path,default=Path("results.json"))
    ap.add_argument("--seed-only",action="store_true",help="Create and validate the initial project only; hand off only participant data, seed Vault and synthetic repo.")
    ns=ap.parse_args()
    root=ns.work.resolve() if ns.work else Path(tempfile.mkdtemp(prefix="loan-inflight-"))
    if ns.work:root.mkdir(parents=True)
    suite=Suite(ns.pm_agent.resolve(),root)
    suite.result["binary_sha256"]=ds(suite.binary)
    suite.result["pm_agent_version"]=subprocess.check_output([str(suite.binary),"--version"],text=True).strip()
    v,repo,raw=suite.seed()
    if ns.seed_only:
        print(json.dumps({"seed":str(v),"synthetic_repo":str(repo),"validation":suite.result["seed_validation"]},ensure_ascii=False))
        return 0
    for label,fn in [("completion",lambda: suite.completion(v,repo))]:
        try:
            complete,result=fn();suite.result["cases"][label]=result
        except Exception as e:
            complete=v;suite.result["cases"][label]=dict(outcome="harness_or_capability_blocked",diagnostic=__import__("traceback").format_exc())
    for label,fn in [("change",lambda:suite.change(complete,raw)),("enhancement",lambda:suite.engineer(v,"enhancement")),("bugfix",lambda:suite.engineer(v,"bugfix"))]:
        try:suite.result["cases"][label]=fn()
        except Exception as e:suite.result["cases"][label]=dict(outcome="harness_or_capability_blocked",diagnostic=__import__("traceback").format_exc())
    # The result deliberately excludes isolated absolute directory paths, traces, credentials, and configuration.
    sanitized=json.dumps(suite.result,ensure_ascii=False,indent=2)+"\n"
    sanitized=sanitized.replace(str(root),"<isolated-root>").replace(str(PACKAGE),"<fixture>")
    ns.out.write_text(sanitized,encoding="utf-8")
    print({k:v["outcome"] for k,v in suite.result["cases"].items()})
    return int(any(x["outcome"]=="harness_or_capability_blocked" for x in suite.result["cases"].values()))
if __name__=="__main__":raise SystemExit(main())

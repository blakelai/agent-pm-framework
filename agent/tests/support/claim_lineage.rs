//! Public wire tests. The scripted reviewer selects a single mapped assertion
//! per derived unit. It has no permission to supply missing proof.
use super::*;
#[tokio::test]
async fn mapped_ac_inherits_only_its_own_reviewed_branch() {
    for protocol in [Protocol::Responses, Protocol::ChatCompletions] {
        let (_dir, w) = fixture();
        let src = "01_Sources/Assets/booking.md";
        let facts = "First print shows the original number. Reprinting preserves the same number.";
        atomic_write(&w.path(src).unwrap(), facts.as_bytes()).unwrap();
        let evd = fixture_evidence(&w, src, facts).await;
        let brd = "04_Requirements/BRD-BOOK.md";
        let prd = "04_Requirements/PRD-BOOK.md";
        let first = "04_Requirements/REQ-FIRST.md";
        let again = "04_Requirements/REQ-REPRINT.md";
        let reply = |name, args| fixture_reply(&protocol, "", vec![call(0, "wire", name, args)]);
        let read = |p: &str| reply("read", json!({"target":p}));
        let done = || fixture_reply(&protocol, "done", vec![]);
        let (url, q, _, server) = server(vec![read(src), read(evd), done()]).await;
        configure_chat(&w, url, &protocol);
        let store = store::Store::open(&w.path(".pm-agent/runtime.sqlite3").unwrap()).unwrap();
        assert!(
            json_chat(&w)
                .arg("Read the booking source")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let id = store.sessions().unwrap()[0].0.clone();
        let load = || store.load::<Session>(&id).unwrap();
        let run = || async {
            let out = json_chat(&w)
                .args(["--session", &id, "Continue"])
                .output()
                .await
                .unwrap();
            if load().draft_preview.is_some() {
                let _ = respond(&w, &id, json!({"action":"approve"}))
                    .output()
                    .await
                    .unwrap();
            }
            assert!(out.status.success(), "{out:?}");
        };
        let mut sources = vec![src.to_owned(), evd.to_owned()];
        let pbi = "05_Backlog/PBI-BOOK.md";
        let tc = "08_Verification/Cases/TC-BOOK.md";
        let mut pending = String::new();
        let mut hold = None;
        let pbi_meta = json!({"work_type":"feature","delivery_status":"proposed","satisfies":["REQ-FIRST","REQ-REPRINT"],"ac_requirements":["AC-01=REQ-FIRST","AC-02=REQ-REPRINT"]});
        let cases = json!({"covers_ac":["PBI-BOOK#AC-02"]});
        let observation =
            "Reprint the same booking. Compare the number on both copies. They must match.";
        let criteria = "- AC-01: First print shows the original number.\n- AC-02: Reprinting preserves the same number.";
        for (path, kind, mut m, body) in [
            (brd, "brd", json!({}), facts),
            (
                prd,
                "prd",
                json!({"parents":[brd],"evidence":["EVD-REG"]}),
                facts,
            ),
            (
                first,
                "requirement",
                json!({"parents":[prd],"evidence":["EVD-REG"],"requirement_kind":"FR"}),
                "First print shows the original number.",
            ),
            (
                again,
                "requirement",
                json!({"parents":[prd],"evidence":["EVD-REG"],"requirement_kind":"FR"}),
                "Reprinting preserves the same number.",
            ),
            (pbi, "pbi", pbi_meta.clone(), criteria),
            (tc, "testcase", cases.clone(), observation),
            (
                "08_Verification/Cases/TC-HELD.md",
                "testcase",
                cases,
                observation,
            ),
            (
                pbi,
                "pbi",
                pbi_meta,
                "- AC-01: First print shows the original number.\n- AC-02: Reprinting preserves the same number.\n- AC-03: First print shows the original booking number.",
            ),
        ] {
            let revision = path == pbi && w.read(pbi).is_ok();
            if revision {
                sources.retain(|s| s != pbi);
                m["ac_requirements"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!("AC-03=REQ-FIRST"));
            }
            if revision || path.ends_with("TC-HELD.md") {
                q.lock().unwrap().extend([reply("ask_clarification",json!({"questions":[{"id":"missing","header":"Old bookings","question":"Print without a number?","affected":[path]}]})),done()]);
                run().await;
                let question = load().clarification_round[0].clone();
                let _ = respond(&w, &id, json!({"action":"defer","question":question}))
                    .output()
                    .await
                    .unwrap();
                q.lock().unwrap().extend([read(&question), done()]);
                run().await;
                pending = format!("\nPrint without a number? Pending. [[{question}]]");
                hold = Some(question);
            }
            let doc_id = Path::new(path).file_stem().unwrap().to_str().unwrap();
            m.as_object_mut().unwrap().extend(json!({"id":doc_id,"type":kind,"title":"Booking","language":w.language().unwrap(),"doc_status":"draft"}).as_object().unwrap().clone());
            let content = note(m, &format!("# Booking\n{body}{pending}")).unwrap();
            let mut checked = sources.clone();
            checked.extend(hold.iter().cloned());
            let receipts = chat_receipts(&load());
            let pin = |path: &str| {
                receipts
                    .iter()
                    .rev()
                    .find(|v| v["document"]["path"] == path && v["source_ref"].is_string())
                    .unwrap()
            };
            let mut citations=checked.iter().map(|p|json!({"source_ref":pin(p)["source_ref"],"start_line":1,"end_line":pin(p)["range"]["end_line"]})).collect::<Vec<_>>();
            let mut rows = assessment_values(&content, src, facts);
            if kind == "pbi" {
                for (i, parent) in [first, again].iter().enumerate() {
                    rows[i + 1]["evidence"] = json!([{"path":parent,"line":pin(parent)["claim_store"]["claims"][1]["line"]}]);
                }
            }
            if revision {
                rows[3]["evidence"] = rows[1]["evidence"].clone();
                rows[4] = json!({"unit_id":5,"classification":"unknown","rationale":"Pending.","evidence":[]});
            }
            if kind == "testcase" {
                let ac = &pin(pbi)["claim_store"]["claims"][2];
                assert!(ac["evidence_ref"].is_string());
                rows[1]["evidence"] = json!([{"path":pbi,"line":ac["line"]}]);
                if hold.is_some() {
                    rows[2] = json!({"unit_id":3,"classification":"unknown","rationale":"Pending.","evidence":[]});
                    citations = vec![
                        json!({"evidence_ref":ac["evidence_ref"]}),
                        citations.pop().unwrap(),
                    ];
                } else {
                    citations.retain(|item| item["source_ref"] == pin(pbi)["source_ref"]);
                }
            }
            let consumer = "08_Verification/Cases/TC-HELD.md";
            let prior = revision.then(|| w.read(consumer).unwrap());
            let base = if revision {
                pin(pbi)["source_ref"].clone()
            } else {
                Value::Null
            };
            let proposal = |citations: &[Value]| {
                reply(
                    "write_draft",
                    json!({"target":path,"base_ref":base,"content":content,"citations":citations}),
                )
            };
            let verdict = |a: &Value| {
                reply(
                    "submit_grounding_review",
                    json!({"checked_sources":checked,"assessments":a,"findings":[]}),
                )
            };
            if kind == "testcase" {
                let sibling = &pin(pbi)["claim_store"]["claims"][1]["evidence_ref"];
                assert!(sibling.is_string());
                let mut other = citations.clone();
                other[0] = json!({"evidence_ref":sibling});
                let before = load().draft_reviews.len();
                q.lock().unwrap().extend([proposal(&other), done()]);
                run().await;
                let after = load();
                assert_eq!(before, after.draft_reviews.len());
                let rejection = chat_receipts(&after).pop().unwrap();
                assert_eq!(rejection["status"], "rejected");
                assert!(
                    rejection.to_string().contains("typed parent edge"),
                    "{rejection}"
                );
                assert!(w.read(path).is_err());
            }
            if !revision && (kind == "pbi" || kind == "testcase") {
                let mut wrong = rows.clone();
                wrong[1]["evidence"] = if kind == "pbi" {
                    rows[2]["evidence"].clone()
                } else {
                    json!([{"path":pbi,"line":pin(pbi)["claim_store"]["claims"][1]["line"]}])
                };
                q.lock()
                    .unwrap()
                    .extend([proposal(&citations), verdict(&wrong), done()]);
                run().await;
                assert!(w.read(path).is_err());
                assert_eq!(chat_receipts(&load()).last().unwrap()["status"], "rejected");
            }
            q.lock()
                .unwrap()
                .extend([proposal(&citations), verdict(&rows), done()]);
            run().await;
            let s = load();
            let result = chat_receipts(&s).pop().unwrap();
            assert_eq!(
                result["status"],
                "saved",
                "{path}: {result} {:?} {:?}",
                chat_receipts(&s).iter().rev().nth(1),
                s.draft_reviews.last().and_then(|v| v.error.as_ref())
            );
            if revision {
                assert_eq!(result["document"]["version"], 2);
                assert_eq!(result["readiness"], "partial");
                assert_eq!(prior.unwrap(), w.read(consumer).unwrap());
                assert!(
                    pm_agent::validation::inspect(&w)
                        .unwrap()
                        .iter()
                        .any(|f| f.file == consumer
                            && f.code == "PENDING_DECISIONS"
                            && f.level == "ERROR")
                );
            }
            if kind == "testcase" {
                let packet = &s.draft_reviews.last().unwrap().packet;
                assert_eq!(packet.reviewed_ac_lines[pbi].len(), 1);
                assert_eq!(packet.plan_holds.len(), usize::from(hold.is_some()));
                assert!(
                    !pm_agent::validation::inspect(&w)
                        .unwrap()
                        .iter()
                        .any(|f| f.file == path && f.level == "ERROR")
                );
            } else {
                sources.push(path.into());
                q.lock().unwrap().extend([read(path), done()]);
                run().await;
            }
        }
        server.abort();
    }
}

use super::*;

fn evidence_guidance() -> String {
    format!(
        include_str!("../../../resources/prompts/task/missing-citations.md"),
        read = contract::READ
    )
}

impl Session {
    pub(in crate::runtime) fn draft_args(&self, w: &Workspace, wire: &Value) -> Result<Value> {
        let Some(chat) = &self.chat else {
            return Ok(wire.clone());
        };
        let pin = |key: &str| authoring::pin(chat, w, key);
        let catalog = discovery::Catalog::new(w);
        let target = tools::string(wire, "target")?;
        let path = if chat.pins.contains_key(target) {
            pin(target)?.path.clone()
        } else {
            catalog.path(target)?
        };
        let mut managed = false;
        let expected = if wire["base_ref"].is_null() {
            ensure!(
                !w.path(&path)?.try_exists()?,
                "Target exists. Read it and supply base_ref."
            );
            None
        } else {
            let base = pin(tools::string(wire, "base_ref")?)?;
            ensure!(base.path == path, "base_ref belongs to another target");
            ensure!(
                base.proof_base == crate::claims::base(w, &path)?,
                "Target proof changed. Read again."
            );
            managed = base.proof_base.is_some();
            Some(&base.sha256)
        };
        let native_markdown = chat.native && wire.get("metadata").is_none();
        let (mut meta, body) = if native_markdown {
            parse_note(tools::string(wire, "content")?)?
        } else {
            authoring::compile(chat, &catalog, &path, wire, expected)?
        };
        if expected.is_none() {
            ensure!(
                !matches!(
                    meta["type"].as_str(),
                    Some("source" | "repository" | "evidence")
                ) && !meta["id"].as_str().is_some_and(|id| id.starts_with("EVD-")),
                "Use pm intake for sources, operator registration for repositories or pm evidence with a mnemonic for new evidence"
            );
        }
        for k in [
            "version",
            "approved",
            "confirmed_at",
            "confirmed_by",
            "pending_decisions",
        ] {
            ensure!(meta.get(k).is_none(), "Omit managed property {k}")
        }
        if native_markdown && let Some(items) = meta.get_mut("planning_refs") {
            for row in items
                .as_array_mut()
                .context("Expected a list of planning references")?
            {
                if let Some(scope) = row.as_object_mut().and_then(|m| m.remove("scope")) {
                    ensure!(
                        row.get("description").is_none(),
                        "Supply only one planning description"
                    );
                    row["description"] = scope;
                }
            }
            *items = authoring::resolve(chat, &catalog, &path, "planning_refs", items)?;
        }
        ensure!(
            meta["advisory_only"] != true || meta["items"].as_array().is_none_or(Vec::is_empty),
            "items schedules work. Omit items for an advisory draft. For sequencing only, move document references to metadata.planning_refs: [{{source_ref}}]. Cite original scoped estimates separately."
        );
        let mut ranges = BTreeMap::new();
        let mut citations = BTreeMap::new();
        let mut resolved = std::collections::BTreeSet::new();
        let prior = expected
            .map(|_| parse_note(&w.read(&path)?).map(|x| x.0))
            .transpose()?;
        let (retained, added) = super::citations::patch(wire, prior.as_ref(), managed)?;
        for row in &retained {
            let src = tools::string(row, "path")?.to_string();
            let digest = tools::string(row, "sha256")?;
            let lo = row["start_line"]
                .as_u64()
                .context("Invalid original range")?;
            let hi = row["end_line"].as_u64().context("Invalid original range")?;
            ensure!(
                hash(w.read(&src)?.as_bytes()) == digest,
                "Prior evidence changed at {src}:{lo}-{hi}. Read that source and replace citations."
            );
            citations.insert(src.clone(), json!({"path":src,"sha256":digest}));
            ranges.insert((src, lo, hi), row.clone());
        }
        for item in added {
            if let Some(key) = item["evidence_ref"]
                .as_str()
                .or(item["decision_ref"].as_str())
            {
                let decision = item.get("decision_ref").is_some();
                let h = chat.references.get(key).with_context(|| {
                    let read = contract::READ;
                    if decision {
                        format!("Unknown decision_ref. Call {read} on the full published Question and copy its current decision_ref.")
                    } else {
                        format!("Unknown evidence_ref. Call {read} on the parent and copy evidence_ref from a supported claim. An EVD ID is a read target, not a claim handle. {}", evidence_guidance())
                    }
                })?;
                resolved.extend(h.expand(w, &path, &meta, decision)?);
                continue;
            }
            let p = pin(tools::string(item, "source_ref")?)?;
            ensure!(p.first != 0, "Read the document before citing it");
            let first = item["start_line"].as_u64().context("start_line")?;
            let last = item["end_line"].as_u64().context("end_line")?;
            let (first, last) = grounding::endpoints(first, last);
            ensure!(
                p.first <= first && first <= last && last <= p.last,
                "Citation outside read range {}:{}-{}",
                p.path,
                p.first,
                p.last
            );
            let version = parse_note(&w.read(&p.path)?)
                .ok()
                .map(|v| v.0["version"].clone());
            ranges.insert((p.path.clone(),first,last),json!({"path":p.path,"version":version,"sha256":p.sha256,"start_line":first,"end_line":last}));
            citations.insert(p.path.clone(), json!({"path":p.path,"sha256":p.sha256}));
        }
        operands::expand(chat, w, &path, &mut meta, &mut ranges)?;
        for row in ranges.values() {
            let path = tools::string(row, "path")?;
            citations.insert(path.to_owned(), json!({"path":path,"sha256":row["sha256"]}));
        }
        resolved.extend(crate::claims::selected_decisions(
            w,
            &chat.references,
            &path,
            &meta,
            &ranges,
        )?);
        for (source, digest, first, last) in resolved {
            let version = parse_note(&w.read(&source)?)
                .ok()
                .map(|v| v.0["version"].clone());
            ranges.insert((source.clone(),first,last),json!({"path":source,"version":version,"sha256":digest,"start_line":first,"end_line":last}));
            citations.insert(source.clone(), json!({"path":source,"sha256":digest}));
        }
        for range in ranges.values() {
            if let Some((asset, sha)) = crate::source_navigation::extraction_origin(
                w,
                tools::string(range, "path")?,
                tools::string(range, "sha256")?,
            )? {
                citations.insert(asset.clone(), json!({"path":asset,"sha256":sha}));
            }
        }
        meta["evidence_ranges"] = json!(ranges.into_values().collect::<Vec<_>>());
        let body = grounding::calculations::render(w, &mut meta, &body)?;
        Ok(
            json!({"path":path,"content":note(meta,&body)?,"citations":citations.into_values().collect::<Vec<_>>(),"expected_hash":expected}),
        )
    }
}
impl Execution<'_> {
    pub(super) async fn write(&mut self, wire: &Value) -> Result<Option<Value>> {
        let w = &self.rt.workspace;
        let args = self.s.draft_args(w, wire)?;
        let path = tools::string(&args, "path")?;
        let (meta, _) = parse_note(tools::string(&args, "content")?)?;
        if let Some(mut feedback) = source_refs::missing_evidence(w, &args, &meta, None)? {
            feedback["error"] = json!(evidence_guidance());
            return Ok(Some(json!({"status":"rejected","findings":[feedback]})));
        }
        let identity = (
            tools::string(&meta, "id")?.to_owned(),
            tools::string(&meta, "type")?.to_owned(),
        );
        let prepare = |s: &Session| self.rt.prepare_document(s, &args);
        let (packet, scoped, report) = match prepare(self.s) {
            Ok(prepared) => prepared,
            Err(e) => {
                if let Some(missing) = e.downcast_ref::<grounding::MissingScopes>() {
                    let mut finding = missing.feedback(path);
                    finding["reason"] = json!(missing.to_string());
                    return Ok(Some(
                        json!({"status":"rejected","outcome":"not_applied","findings":[finding]}),
                    ));
                }
                return Err(e);
            }
        };
        let (m, _) = parse_note(&packet.candidate)?;
        ensure!(
            !crate::draft_lifecycle::controlled_status(&m) || m.get("workflow_status").is_none(),
            "Remove workflow_status. Use doc_status for controlled documents and delivery_status for PBI execution."
        );
        let mut result = json!({"status":"unchanged","document":{"id":m["id"],"path":path,"version":m["version"],"sha256":packet.candidate_sha256,"ref":wire["base_ref"]},"findings":report.gaps,"readiness":report.readiness(),"validation":report,"affected_documents":[],"review":"unverified"});
        let unchanged = args["expected_hash"] == packet.candidate_sha256;
        let verified = if unchanged {
            crate::claims::verified(w, &packet)?
        } else {
            None
        };
        let recheck = unchanged && verified.is_none() && self.s.state().recheck;
        if unchanged && !recheck {
            let saved = self
                .s
                .reviewed_save(w, path)
                .filter(|r| r.candidate_sha256 == packet.candidate_sha256);
            if let Some(r) = saved {
                result["review_contract"] = json!(r.packet.contract);
                result["review"] = if r.packet.contract == packet.contract
                    && packet.fingerprint()? == r.packet_sha256
                {
                    json!("supported")
                } else {
                    json!("historical")
                };
            }
            if let Some(receipt) = verified {
                result["review"] = json!("supported");
                result["claim_proof"] = json!(receipt);
            } else if result["review"] == "supported" {
                result["review"] = json!("unverified");
            }
            if result["review"] != "supported" {
                result["readiness"] = json!("partial");
                let (code, reason) = if saved.is_some() {
                    (
                        "historical_review",
                        "The earlier review is historical. It does not attest the current policy and packet.",
                    )
                } else {
                    (
                        "unverified_basis",
                        "No current verified save for these bytes.",
                    )
                };
                result["validation"]["blocked_operations"] =
                    json!(["rely_on_incomplete_scope", "promote"]);
                result["validation"]["proof"] = result["review"].clone();
                result["findings"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"code":code,"path":path,"reason":reason}));
            }
            return Ok(Some(result));
        }
        if let Some(feedback) = source_refs::metadata_feedback(w, &args, &packet.candidate)? {
            return Ok(Some(json!({"status":"rejected","findings":[feedback]})));
        }
        let baseline = draft_write::baseline(w, &packet)?;
        let repair = !report.requires_review && !recheck;
        if recheck {
            result["validation"]["requires_review"] = json!(true);
        }
        if !repair {
            let review = loop {
                match self
                    .rt
                    .review_draft(
                        self.s,
                        self.call,
                        &packet,
                        self.events,
                        self.cancel,
                        self.steering,
                    )
                    .await
                {
                    Ok(Some(review)) => break review,
                    Ok(None) => return Ok(None),
                    Err(e) => {
                        let chain = self.s.review_chain(self.call.local_id())?;
                        if chain.len() == 1
                            && grounding::mechanical_repair(&e)
                            && chain[0].contract_repair.is_some()
                        {
                            ensure!(
                                !self.cancel.is_cancelled(),
                                "Cancelled before review repair"
                            );
                            if self.steering.is_cancelled() {
                                return Ok(None);
                            }
                            let (current, scope, _) = prepare(self.s)?;
                            ensure!(
                                scope == scoped
                                    && current.fingerprint()? == packet.fingerprint()?,
                                "Draft or evidence changed before review repair"
                            );
                            // review_draft verifies the original wire response, execution, budget
                            // and live authority again before spending the sole repair allowance.
                            continue;
                        }
                        let invalid = chain.last().is_some_and(|r| {
                            r.outcome == Some(grounding::ReviewOutcome::InvalidResponse)
                                && r.response.is_some()
                        });
                        let diagnostics=chain.last().filter(|_|invalid).and_then(|r|r.support_diagnostics(w)).unwrap_or_else(||chain.last().and_then(|r|r.error.as_deref()).filter(|_|invalid).and_then(|e|{
                            if let Some((_,detail))=e.split_once("Allocation unit "){
                                return Some(json!({"code":"allocation_proof","field":"units","reason":format!("Allocation unit {detail}"),"repair":"For demand cite its original interval. For derived capacity use a calculation slot with named role and periods. Cite People rows, Planning formula, Iterations, Project and the original scope or demand line. Confirm only current premises."}));
                            }
                            e.contains("Supported candidate unit").then(||json!({"code":"independent_support","field":"units","reason":e,"repair":"Read the original or select an eligible current claim for this unit."}))
                        }).into_iter().collect());
                        return Ok(Some(
                            json!({"suggestions_only":chain.last().map(|r|r.located_suggestions()).unwrap_or_default(),"findings":diagnostics,"status":if invalid {"rejected"} else {"failed"},"outcome":"not_applied","code":"review_failed","reason":format!("{e:#}"),"target":path,"candidate_sha256":packet.candidate_sha256,"attempts":chain.len()}),
                        ));
                    }
                }
            };
            if !matches!(review.decision, grounding::Decision::Supported) {
                let findings=review.findings.iter().map(|f|json!({"unit_id":f.unit_id,"claim":f.claim,"reason":f.reason,"rule":f.rule,"correction":f.correction,"objection":f.objection,"scope_anchor":f.scope_anchor,"action":if f.decision_impact.as_deref()==Some("decision"){"decision_required"}else{"revision_required"}})).collect::<Vec<_>>();
                return Ok(Some(
                    json!({"status":"rejected","review":review.decision,"findings":findings,"target":path,"outcome":"not_applied"}),
                ));
            }
            review.check_ranges(&meta["evidence_ranges"])?;
        }
        self.rt.verify_reviewed_draft(self.s, self.call, &packet)?;
        if self.s.draft_preview.is_none() && self.s.requires_draft_preview(w, &args, &packet)? {
            let preview = DraftPreview::new(w, self.call, &args, &packet, scoped)?;
            let _ = self.events.send(Event::Notice(preview.text.clone()));
            self.s.await_confirmation(preview);
            return Ok(None);
        }
        if let Some(preview) = &self.s.draft_preview {
            ensure!(preview.confirmed_at.is_some(), "Confirm preview");
            preview.ensure_current(self.rt, self.call, &args, self.s)?;
        }
        let affected = report.affected_documents;
        let fingerprint = packet.fingerprint()?;
        let publication = if repair {
            None
        } else {
            let observation = self
                .s
                .review_chain(self.call.local_id())?
                .last()
                .copied()
                .context("Missing review")?;
            Some(crate::claims::prepare(
                w,
                &packet,
                observation.review.as_ref().context("Missing review")?,
            )?)
        };
        self.begin()?;
        draft_write::Reviewed {
            packet: &packet,
            identity: scoped.then_some(&identity),
            baseline: Some(&baseline),
        }
        .commit_with_proof(self.rt, self.s, self.call, &args, publication.as_ref())?;
        if let Some(publi) = publication {
            result["claim_proof"] = json!(publi.receipt);
        }
        let key = format!("R{}", &packet.candidate_sha256[..20]);
        self.s.state().pins.insert(
            key.clone(),
            discovery::Pin {
                document_id: Some(identity.0.clone()),
                path: path.into(),
                sha256: packet.candidate_sha256.clone(),
                first: 0,
                last: 0,
                proof_base: if let Some(publication) = result.get("claim_proof") {
                    Some(crate::claims::published_base(publication)?)
                } else {
                    crate::claims::base(w, path)?
                },
            },
        );
        result["document"]["ref"] = json!(key);
        result["status"] = json!("saved");
        result["affected_documents"] = json!(affected);
        result["review"] = json!(if repair { "not_required" } else { "supported" });
        result["sha256"] = json!(packet.candidate_sha256);
        result["native_revision"] = json!(true);
        result["arguments_sha256"] = json!(hash(&serde_json::to_vec(wire)?));
        if repair {
            result["repair"] = json!("remove_legacy_workflow_status");
        } else {
            result["grounding_review"] =
                json!({"decision":"supported","packet_sha256":fingerprint});
        }
        if let Some(preview) = &self.s.draft_preview {
            result["applied_preview"] =
                json!({"id":preview.id,"path":preview.path,"confirmed_at":preview.confirmed_at});
        }
        Ok(Some(result))
    }
}

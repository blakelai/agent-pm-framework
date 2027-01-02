use super::*;
#[derive(Debug, Serialize, Deserialize, Clone)]
pub(super) struct Pin {
    // Historical attribution only. Never authorize edits from this snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
    pub path: String,
    pub sha256: String,
    #[serde(default)]
    pub proof_base: Option<String>,
    pub first: u64,
    pub last: u64,
}
pub(super) async fn search(w: &Workspace, a: &Value) -> Result<Value> {
    let mut basis = a.clone();
    basis.as_object_mut().unwrap().remove("cursor");
    let key = hash(basis.to_string().as_bytes());
    let offset = if let Some(cursor) = a["cursor"].as_str() {
        cursor
            .strip_prefix(&format!("{key}."))
            .context("Changed query")?
            .parse::<usize>()?
    } else {
        0
    };
    let mut args = a.get("filters").cloned().unwrap_or(json!({}));
    args["offset"] = json!(offset);
    let name = match a["scope"].as_str().unwrap() {
        "repository" | "openwiki" => {
            args["query"] = a["query"].clone();
            args["include_code"] = json!(a["scope"] == "repository");
            "query_context"
        }
        "source" => {
            if !a["query"].as_str().unwrap().is_empty() {
                args["prefix"] = a["query"].clone();
            }
            "list_source_files"
        }
        _ => {
            args["query"] = a["query"].clone();
            args["scope"] = a["scope"].clone();
            if let Some(kind) = args.as_object_mut().unwrap().remove("kind") {
                args["type"] = kind;
            }
            "query_documents_v2"
        }
    };
    if name != "query_context" && a["limit"].is_number() {
        args["limit"] = a["limit"].clone();
    }
    let data = tools::execute(w, name, &args).await?;
    let mut items = ["documents", "sources", "files"]
        .iter()
        .find_map(|k| data[*k].as_array())
        .cloned()
        .unwrap_or_default();
    let mut next = data["next_offset"].as_u64();
    if let Some(limit) = a["limit"].as_u64()
        && items.len() > limit as usize
    {
        items.truncate(limit as usize);
        next = Some(offset as u64 + limit);
    }
    for item in &mut items {
        if name == "query_documents_v2" {
            let text = w.read(tools::string(item, "path")?)?;
            ensure!(
                hash(text.as_bytes()) == item["sha256"],
                "Document changed during search"
            );
            let query = a["query"].as_str().unwrap().to_lowercase();
            let line = text.lines().find(|line| {
                !line.is_empty() && *line != "---" && line.to_lowercase().contains(&query)
            });
            item["snippet"] = json!(
                line.or_else(|| item["title"].as_str())
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect::<String>()
            );
        } else {
            item["snippet"] = item["excerpt"].clone();
        }
        if let (Some(snap), Some(path)) = (item["snapshot_id"].as_str(), item["path"].as_str())
            && let Some(relative) =
                path.strip_prefix(&format!("03_Systems/Snapshots/{snap}/files/"))
        {
            item["source_path"] = json!(relative);
        }
        if item["kind"].is_null() {
            item["kind"] = item["type"].clone();
        }
        if name == "list_source_files" && item["sha256"].is_null() {
            item["sha256"] = json!(hash(w.read(tools::string(item, "path")?)?.as_bytes()));
        }
        if item["sha256"].is_string() && item["can_read_document"] != false {
            item["locator"] = json!({"path":item["path"],"sha256":item["sha256"]});
        }
    }
    Ok(json!({"status":"ok","items":items,"next_cursor":next.map(|n|format!("{key}.{n}"))}))
}
/// One invocation owns the snapshot, including any load failure. Rechecking
/// a preview under the writer lock always starts with a fresh catalog.
pub(super) struct Catalog<'a> {
    pub(super) workspace: &'a Workspace,
    #[cfg(test)]
    pub(super) loads: std::cell::Cell<usize>,
    records: std::cell::OnceCell<Result<crate::records::Records>>,
}
impl<'a> Catalog<'a> {
    pub(super) fn new(workspace: &'a Workspace) -> Self {
        Self {
            workspace,
            #[cfg(test)]
            loads: Default::default(),
            records: Default::default(),
        }
    }

    pub(super) fn by_id(&self, id: &str) -> Result<&crate::workspace::Document> {
        self.records
            .get_or_init(|| {
                #[cfg(test)]
                self.loads.set(self.loads.get() + 1);
                crate::records::Records::for_edit(self.workspace)
            })
            .as_ref()
            .map_err(|e| anyhow::anyhow!("{e:#}"))?
            .by_id(id)
    }

    pub(super) fn path(&self, target: &str) -> Result<String> {
        if target.contains('/') || target.ends_with(".md") {
            return Ok(target.to_string());
        }
        Ok(self.by_id(target)?.path.clone())
    }
}

pub(super) async fn read(w: &Workspace, s: &mut Session, a: &Value) -> Result<Value> {
    let catalog = Catalog::new(w);
    let target = &a["target"];
    let path = if let Some(id) = target.as_str() {
        if let Some(p) = s.state().pins.get(id) {
            anyhow::bail!(
                "This is a source_ref. Use read with target {:?} or use the source_ref in citations",
                p.path
            );
        }
        if id.starts_with("80_Templates/") && !w.path(id)?.try_exists()? {
            anyhow::bail!(
                "No template at {id}. Use search for current paths. A delivery_plan needs no template."
            );
        }
        catalog.path(id)?
    } else {
        tools::execute(
            w,
            "query_context",
            &json!({"query":target["path"],"expect_sha256":target["sha256"]}),
        )
        .await?;
        tools::string(target, "path")?.to_string()
    };
    ensure!(
        !path.starts_with("03_Systems/Snapshots/") || target.is_object(),
        "Use a pinned repository locator"
    );
    let relative = w
        .path(&path)?
        .strip_prefix(&w.root)?
        .to_string_lossy()
        .to_ascii_lowercase();
    ensure!(
        !relative.starts_with(".agents/skills/") && !relative.starts_with("90_agent/playbooks/"),
        "Use a registered Skill name. Method instructions cannot be evidence."
    );
    ensure!(
        !crate::claims::reserved(&relative),
        "Read the reviewed document, not its generated proof"
    );
    let data = tools::execute(w, "read_document", &json!({"path":path})).await?;
    if target.is_object() {
        ensure!(data["sha256"] == target["sha256"], "Stale source locator")
    }
    let text = data["content"].as_str().context("Missing document")?;
    let first = a["start_line"].as_u64().unwrap_or(1);
    let last = a["end_line"]
        .as_u64()
        .unwrap_or(u64::MAX)
        .min(first.saturating_add(399));
    let mut content = String::new();
    let mut end = 0;
    for (i, line) in text
        .lines()
        .enumerate()
        .skip((first - 1) as usize)
        .take(last.checked_sub(first).context("Invalid end_line")? as usize + 1)
    {
        if content.len() + line.len() > 32000 {
            break;
        }
        end = i as u64 + 1;
        content.push_str(&format!("{end} {line}\n"));
    }
    ensure!(end >= first, "No complete lines in requested window");
    let sha256 = tools::string(&data, "sha256")?.to_string();
    let meta = parse_note(text).map(|v| v.0).unwrap_or_default();
    let handle = format!(
        "R{}",
        &hash(
            json!([s.id, path, sha256, first, end])
                .to_string()
                .as_bytes()
        )[..20]
    );
    let mut result = json!({"status":"ok","document":{"id":meta["id"],"version":meta["version"],"path":path,"sha256":sha256,"review_state":data["review_state"]},"source_ref":handle,"range":{"start_line":first,"end_line":end},"content":content,"next_line":(end<text.lines().count() as u64).then_some(end+1)});
    if crate::workspace::report_view(&path, &meta) {
        result["document"]["id"] = Value::Null;
        result["document"]["view_id"] = meta["id"].clone();
    }
    authoring::inspect(s.state(), &catalog, text, &mut result);
    if result.get("editable_content").is_some() {
        result["existing_citations"] = json!(citations::project(w, &meta, &handle));
    }
    let session = s.id.clone();
    crate::claims::read_claims(w, &session, &mut s.state().references, &mut result)?;
    let proof_base = crate::claims::base(w, &path)?;
    s.state().pins.insert(
        handle.clone(),
        Pin {
            document_id: result["document"]["id"]
                .as_str()
                .filter(|id| {
                    catalog
                        .by_id(id)
                        .is_ok_and(|d| d.path == path && d.hash == sha256)
                })
                .map(str::to_owned),
            path,
            sha256,
            first,
            last: end,
            proof_base,
        },
    );
    let state = s.state();
    if let Some(pin) = state.pins.get(&handle) {
        operands::offer(state, w, pin, &handle, &mut result);
    }
    Ok(result)
}

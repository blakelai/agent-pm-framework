//! Only an operator-approved allocation publication can create a grant.
//! The request revision is an optimistic pin, never authority by itself.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct AllocationPremise {
    revision: String,
    pins: BTreeMap<String, String>,
    pub(crate) description: String,
}

impl AllocationPremise {
    pub(crate) fn current(w: &Workspace) -> Result<Self> {
        let project = w.read(PROJECT)?;
        let people = w.read(PEOPLE)?;
        let planning = w.read(PLANNING)?;
        let metadata = parse_note(&project)?.0;
        let id = metadata["id"].as_str().context("Missing project ID")?;
        let (lines, values) = crate::planning::nominal(&people, id)?;
        formula_line(&planning, false)
            .context("Require the canonical Planning capacity formula")?;
        let revision = input_digest(
            &hash(project.as_bytes()),
            &hash(people.as_bytes()),
            &hash(planning.as_bytes()),
        );
        let pins = [
            (PROJECT, project.as_str()),
            (PEOPLE, people.as_str()),
            (PLANNING, planning.as_str()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), hash(v.as_bytes())))
        .collect();
        let source = people.lines().collect::<Vec<_>>();
        let rows = lines
            .into_iter()
            .map(|n| format!("{n}: {}", source[n - 1]))
            .collect::<Vec<_>>()
            .join("\n");
        let description = format!(
            "Confirm nominal capacity inputs only for project {id} and the listed plan targets. No assignment or delivery commitment.\n{PEOPLE} — Person | Role | Sprint | Project | FTE | Workdays | Absence | Focus | Reserve\n{rows}\n{PLANNING} — {FORMULA}\nPerson-days: {}\nInput revision: {revision}",
            values["total_person_days"]
        );
        Ok(Self {
            revision,
            pins,
            description,
        })
    }
    pub(crate) fn request(&self) -> Value {
        json!({"kind":"allocation_capacity","revision":self.revision})
    }
    pub(crate) fn verify(w: &Workspace, meta: &Value) -> Result<Self> {
        let current = Self::current(w)?;
        ensure!(
            meta["allocation_request"] == current.request(),
            "Missing allocation request or changed project inputs. Review the current premises before confirmation."
        );
        Ok(current)
    }
    pub(crate) fn publication(
        &self,
        w: &Workspace,
        meta: &Value,
        id: &str,
        pins: &mut BTreeMap<String, String>,
    ) -> Result<String> {
        let current = Self::verify(w, meta)?;
        ensure!(
            current.revision == self.revision,
            "Allocation preview changed"
        );
        pins.extend(current.pins);
        Ok(format!(
            "Confirmed nominal capacity inputs for this scope only (no assignment or delivery commitment).\n{}",
            Self::marker(id, &self.revision)
        ))
    }
    fn marker(id: &str, revision: &str) -> String {
        format!("<!-- allocation_capacity/v1:{id}:{revision} -->\n")
    }
    pub(super) fn approved(
        packet: &Packet,
        meta: &Value,
        answer: &ResolvedAnswer,
    ) -> Option<String> {
        let request = &meta["allocation_request"];
        if request["kind"] != "allocation_capacity"
            || !meta["affected_paths"]
                .as_array()?
                .iter()
                .any(|p| p == &packet.path)
        {
            return None;
        }
        let revision = request["revision"].as_str()?;
        let asset = packet
            .sources
            .iter()
            .find(|s| s.path == answer.answer_path && s.sha256 == answer.answer_sha256)?;
        let id = &answer.question_id;
        let start = format!("{}### {id}\n", Self::marker(id, revision));
        (asset.content.matches(&start).count() == 1
            && crate::clarification::conclusion_lines(&asset.content, id).is_ok())
        .then(|| revision.to_owned())
    }
}

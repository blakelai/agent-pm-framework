//! Advisory execution data. The accepted history item still owns the objective.
use super::*;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Proposal {
    Active,
    Blocked,
    Done,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(in crate::runtime) struct Delegation {
    pub(super) outcomes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) coverage_pbis: Vec<crate::traceability::CoverageTarget>,
    pub(super) steps: Vec<String>,
    pub(super) proposal: Proposal,
    pub(in crate::runtime) aside: bool,
    #[serde(default)]
    pub(super) stalled: bool,
    skills: Vec<String>,
}

const KINDS: [&str; 6] = [
    "brd",
    "prd",
    "requirement",
    "pbi",
    "testcase",
    "delivery_plan",
];

pub(in crate::runtime) fn specs() -> [ToolSpec; 2] {
    let steps = json!({"type":"array","items":{"type":"string","minLength":1,"maxLength":240},"minItems":1,"maxItems":16});
    [
        ToolSpec {
            name: "create_task".into(),
            description: tool_text!(author.create_task).into(),
            parameters: json!({"type":"object","properties":{"coverage_pbis":{"type":"array","items":{"type":"string","minLength":1,"maxLength":120},"maxItems":64,"uniqueItems":true},"outcomes":{"type":"array","items":{"type":"string","enum":KINDS},"maxItems":6,"uniqueItems":true},"steps":steps},"required":["outcomes","steps"],"additionalProperties":false}),
        },
        ToolSpec {
            name: "update_task".into(),
            description: tool_text!(author.update_task).into(),
            parameters: json!({"type":"object","properties":{"proposal":{"type":"string","enum":["active","blocked","done"]},"steps":steps},"required":["steps","proposal"],"additionalProperties":false}),
        },
    ]
}

impl Delegation {
    pub(super) fn order(&self) -> Vec<&'static str> {
        self.outcomes
            .iter()
            .filter_map(|s| KINDS.iter().copied().find(|k| k == s))
            .collect()
    }
}

impl Session {
    pub(in crate::runtime) fn protects_pbi(&self, path: &str, meta: &Value) -> bool {
        let Some(plan) = &self.delegation else {
            // A refused or omitted binding cannot enable edits before pinning.
            return meta["type"] == "pbi"
                && self
                    .chat_objective
                    .and_then(|i| self.history.get(i))
                    .and_then(user_text)
                    .and_then(workflow::requested)
                    .is_some_and(|kinds| kinds == ["testcase"]);
        };
        plan.coverage_pbis
            .iter()
            .any(|p| p.path == path || meta["id"] == p.id)
            || (meta["type"] == "pbi"
                && plan.outcomes.iter().any(|k| k == "testcase")
                && !plan.outcomes.iter().any(|k| k == "pbi"))
    }

    pub(in crate::runtime) fn available_during_task(&self, name: &str) -> bool {
        !self.delegation.as_ref().is_some_and(|p| p.aside) || Self::task_read(name)
    }

    pub(in crate::runtime) fn task_read(name: &str) -> bool {
        matches!(
            name,
            "read_document"
                | "query_documents_v2"
                | "query_context"
                | "system_context"
                | "list_source_files"
                | "list_documents"
                | "search_documents"
        )
    }

    pub(in crate::runtime) fn task_control(
        &mut self,
        w: &Workspace,
        name: &str,
        args: &Value,
    ) -> Result<Value> {
        let index = self.chat_objective.context("No accepted Chat objective")?;
        ensure!(
            self.selection().is_none() && !self.goal.as_ref().is_some_and(Goal::is_active),
            "Finish the selected operation first"
        );
        let steps: Vec<String> = serde_json::from_value(args["steps"].clone())?;
        ensure!(
            steps.iter().all(|s| !s.trim().is_empty()),
            "Describe each step"
        );
        if name == "create_task" {
            let input = user_text(&self.history[index]).context("Missing user input")?;
            let outcomes: Vec<String> = serde_json::from_value(args["outcomes"].clone())?;
            let ids = serde_json::from_value::<Option<Vec<String>>>(args["coverage_pbis"].clone())?
                .unwrap_or_default();
            // A TC-only checklist already owns the task and its outcomes.
            // Its initial tool call may add read-only pins exactly once.
            let compatible = workflow::requested(input).is_none_or(|requested| {
                requested == ["testcase"] && outcomes == requested && !ids.is_empty()
            });
            ensure!(
                self.delegation.is_none()
                    && compatible
                    && self
                        .rewind_contexts
                        .get(&index)
                        .is_some_and(|c| c.clarification_answer == Some(false))
                    && self
                        .operation
                        .as_ref()
                        .is_some_and(|op| op.start == index + 1)
                    && !self.history[index + 1..]
                        .iter()
                        .any(|m| m["role"] == "user"),
                "Only the initial user request can establish a task. Keep existing outcomes."
            );
            let mut coverage_pbis = vec![];
            if !ids.is_empty() {
                ensure!(
                    outcomes.iter().any(|k| k == "testcase"),
                    "Coverage targets require testcase work"
                );
                let records = crate::records::Records::for_edit(w)?;
                for id in ids {
                    coverage_pbis.push(crate::traceability::CoverageTarget::bind(&records, id)?);
                }
            }
            self.delegation = Some(Delegation {
                outcomes,
                coverage_pbis,
                steps,
                proposal: Proposal::Active,
                aside: false,
                stalled: false,
                skills: self.selected_skills.clone(),
            });
        } else {
            let plan = self
                .delegation
                .as_mut()
                .filter(|p| !p.aside)
                .context("No active delegation to update")?;
            plan.proposal = serde_json::from_value(args["proposal"].clone())?;
            plan.steps = steps;
        }
        Ok(json!({"task_id":format!("{}:chat:{index}",self.id),"status":"plan_recorded"}))
    }

    pub(in crate::runtime) fn resume_delegation(&mut self) {
        if let Some(plan) = &mut self.delegation {
            self.selected_skills = plan.skills.clone();
            plan.aside = false;
            plan.stalled = false;
            plan.proposal = Proposal::Active;
        }
    }
}

impl Session {
    // Compare completed reads without wire IDs or checklist prose. A new
    // proposal gets one opportunity to explain itself for the same proof.
    pub(in crate::runtime) fn repeated_plan(
        &mut self,
        w: &Workspace,
        seen: &mut std::collections::BTreeSet<String>,
        reads: &[(usize, String, Value)],
        events: &UnboundedSender<Event>,
    ) -> Result<bool> {
        let Some(Task {
            kind: Kind::Chat,
            id,
            workflow: Some(progress),
            artifacts,
            ..
        }) = self.task_status(w)?
        else {
            return Ok(false);
        };
        let proof = progress.proof_key(&id, &artifacts, None)?;
        let mut evidence = std::collections::BTreeSet::new();
        for (index, name, args) in reads {
            let result = self
                .history
                .get(*index)
                .context("Missing completed task read")?;
            let output = result.get("output").unwrap_or(&result["content"]);
            evidence.insert(hash(&serde_json::to_vec(&(name, args, output))?));
        }
        let key = hash(&serde_json::to_vec(&(proof, progress.proposal, evidence))?);
        if seen.insert(key) {
            return Ok(false);
        }
        self.pause_unchanged(&progress, events);
        Ok(true)
    }
}

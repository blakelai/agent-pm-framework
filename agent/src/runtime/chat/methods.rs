//! Chat owns one replaceable specialist alongside explicit operator selections.
//! A read activates instructions for later requests. It never creates an evidence pin.
use super::*;

const ROUTER: &str = "pm-workflow";

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub(in crate::runtime) struct Selection {
    specialist: Option<String>,
    cleared: bool,
}

impl Selection {
    fn roots(&self, user: &[String]) -> Vec<String> {
        let mut roots = Vec::new();
        if !self.cleared {
            roots.push(ROUTER.to_owned());
        }
        for name in user.iter().chain(&self.specialist) {
            if !roots.contains(name) {
                roots.push(name.clone());
            }
        }
        roots
    }

    fn context(&self, w: &Workspace, user: &[String]) -> Result<skills::Guidance> {
        let mut active = Catalog::chat(w, &self.roots(user))?;
        if self.cleared {
            active.catalog.clear();
            active.methods =
                "\nSkills cleared by operator. Wait for explicit user selection.\n".into();
        } else {
            active.methods.push_str(&format!(
                "\nUser-selected methods: {}. Current specialist: {}.\n",
                serde_json::to_string(user)?,
                self.specialist.as_deref().unwrap_or("none")
            ));
        }
        Ok(active)
    }
}

impl Session {
    fn effective_methods(&self) -> Option<&Selection> {
        let chat = self.chat.as_ref()?;
        Some(if self.pending.is_empty() {
            &chat.selection
        } else {
            &chat.request_selection
        })
    }

    pub(crate) fn active_skill_names(&self) -> Vec<String> {
        self.effective_methods().map_or_else(
            || self.selected_skills.clone(),
            |selection| selection.roots(&self.selected_skills),
        )
    }

    pub(in crate::runtime) fn method_context(&self, w: &Workspace) -> Result<skills::Guidance> {
        self.effective_methods()
            .context("Missing Chat")?
            .context(w, &self.selected_skills)
    }

    // Empty names mean an explicit operator clear. Ordinary prose never calls this.
    pub fn select_skills(&mut self, w: &Workspace, names: &[String]) -> Result<()> {
        ensure!(
            self.pending.is_empty(),
            "Handle pending tools before changing Skills"
        );
        let mut selected = if names.is_empty() || self.is_chat() {
            Vec::new()
        } else {
            self.selected_skills.clone()
        };
        for name in names {
            if !selected.contains(name) {
                selected.push(name.clone());
            }
        }
        if let Some(chat) = &mut self.chat {
            let next = Selection {
                cleared: selected.is_empty(),
                specialist: None,
            };
            next.context(w, &selected)?;
            chat.selection = next;
        } else {
            Catalog::discover(w)?.resolve(&selected)?;
        }
        self.selected_skills = selected;
        Ok(())
    }

    pub(in crate::runtime) fn chat_selection(
        &mut self,
        w: &Workspace,
        flags: &[String],
        text: &str,
        rewind: &mut RewindContext,
    ) -> Result<Vec<String>> {
        self.state().native = false;
        self.state().submission = None;
        self.state().recheck = false;
        let prefix = skills::requested(text)?;
        if !flags.is_empty() || !prefix.is_empty() {
            let mut requested = flags.to_vec();
            requested.extend(prefix);
            self.select_skills(w, &requested)?;
            // Flags belong to the checkpoint. Re-parse leading tokens in edited text.
            if !flags.is_empty() {
                rewind.skills = flags.to_vec();
                rewind.methods = Some(Selection::default());
            }
        }
        Ok(self.selected_skills.clone())
    }

    pub(in crate::runtime) fn verify_pending_methods(&self, w: &Workspace) -> Result<()> {
        if self.is_chat() && !self.pending.is_empty() {
            if self.pending.iter().any(|call| call.name == "write_draft") {
                ensure!(self.chat.as_ref().is_some_and(|c| c.request_standard == hash(grounding::STANDARD.as_bytes())),
                    "Document Authoring Standard changed. Discard the pending draft and resubmit under current guidance.");
            }
            let active = self.method_context(w)?;
            ensure!(
                self.skill_history
                    .last()
                    .is_some_and(|a| a.skills == active.stamps),
                "Skills changed while a tool is pending. Restore the recorded files or discard the pending operation."
            );
        }
        Ok(())
    }

    pub(super) fn activate_method(&mut self, w: &Workspace, name: &str) -> Result<Value> {
        let chat = self.chat.as_mut().context("Missing Chat")?;
        ensure!(!chat.selection.cleared, "Skills cleared by operator");
        let next = Selection {
            specialist: (name != ROUTER).then(|| name.to_owned()),
            cleared: false,
        };
        let active = next.context(w, &self.selected_skills)?;
        let response = json!({"status":"ok","kind":"skill","name":name,"skills":active.stamps});
        // Only preparing a model request records an activation. The read receipt
        // identifies the requested methods, not authority for remaining calls.
        chat.selection = next;
        Ok(response)
    }
}

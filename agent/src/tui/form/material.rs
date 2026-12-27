use super::Form;
use crate::editing::{Edit, Entry, Target};

pub(super) struct Controls {
    pub(super) advanced: bool,
    pub(super) correction: bool,
    pub(super) generate_body: bool,
}
impl Controls {
    pub(super) fn new(edit: &mut Edit) -> Option<Self> {
        edit.review_metadata()?;
        Some(Self {
            advanced: false,
            correction: false,
            generate_body: edit.initialize_review_form(),
        })
    }
}

impl Form {
    pub(super) fn readonly(&self, entry: &Entry) -> bool {
        self.edit
            .review_metadata()
            .is_some_and(|m| m["source_id"] != m["target_id"])
            && matches!(&entry.target, Target::Property(k) if k == "locator")
    }

    pub(super) fn entries(&self) -> Vec<Entry> {
        let mut entries = self.edit.entries();
        let Some(controls) = &self.material else {
            return entries;
        };
        let meta = self.edit.review_metadata().unwrap();
        let mut fields = vec![
            ("coverage", msg!(form.material_coverage)),
            ("locator", msg!(form.material_locator)),
            ("review_scope", msg!(form.material_review_scope)),
            ("review_method", msg!(form.material_review_method)),
            ("review_basis", msg!(form.material_review_basis)),
            ("findings", msg!(form.material_findings)),
            ("outcome", msg!(form.material_outcome)),
        ];
        if meta["coverage"] == "partial"
            || meta["outcome"].as_str().is_some_and(|v| v != "verified")
        {
            fields.push(("follow_up", msg!(form.material_follow_up)));
        }
        if controls.correction {
            fields.push(("previous_records", msg!(form.material_previous_records)));
        }
        fields.extend([
            ("reviewed_by", msg!(form.material_reviewed_by)),
            ("reviewed_at", msg!(form.material_reviewed_at)),
        ]);
        if controls.advanced {
            fields.extend([
                ("title", msg!(form.material_title)),
                ("owner", msg!(form.material_owner)),
                ("Document content (Markdown)", msg!(form.material_body)),
            ]);
        }
        fields
            .into_iter()
            .filter_map(|(key, label)| {
                let index = entries.iter().position(|e| e.label == key)?;
                let mut entry = entries.remove(index);
                entry.label = if self.readonly(&entry) {
                    format!(msg!(fmt form.fixed_field), label = label)
                } else {
                    label.into()
                };
                Some(entry)
            })
            .collect()
    }
}

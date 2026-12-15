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
            ("coverage", "Where · Coverage"),
            ("locator", "Where · Locator"),
            ("review_scope", "Where · Scope"),
            ("review_method", "How · Method"),
            ("review_basis", "How · Basis"),
            ("findings", "Result · Findings"),
            ("outcome", "Result · Outcome"),
        ];
        if meta["coverage"] == "partial"
            || meta["outcome"].as_str().is_some_and(|v| v != "verified")
        {
            fields.push(("follow_up", "Result · Follow-up"));
        }
        if controls.correction {
            fields.push(("previous_records", "Correction · Previous review links"));
        }
        fields.extend([
            ("reviewed_by", "Who · Reviewer"),
            ("reviewed_at", "When · Actual time"),
        ]);
        if controls.advanced {
            fields.extend([
                ("title", "Advanced · Title"),
                ("owner", "Advanced · Owner"),
                ("Document content (Markdown)", "Advanced · Markdown body"),
            ]);
        }
        fields
            .into_iter()
            .filter_map(|(key, label)| {
                let index = entries.iter().position(|e| e.label == key)?;
                let mut entry = entries.remove(index);
                entry.label = if self.readonly(&entry) {
                    format!("{label} (fixed)")
                } else {
                    label.into()
                };
                Some(entry)
            })
            .collect()
    }
}

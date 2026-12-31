//! Vault-relative path categories and the independent scopes that consume them.
use std::{ffi::OsStr, path::Path};

pub(crate) const RUN_ARCHIVE: &str = "90_Agent/Run-Archive-v1";
// Explicit knowledge documents outside the project folders. Never grant access
// to application code, build outputs, configuration or arbitrary sibling files.
pub(crate) const GUIDES: &[&str] = &[
    "agent/README.md",
    "agent/Implementation.md",
    "agent/Interaction.md",
    "agent/Troubleshooting.md",
    "agent/Skills.md",
    "agent/Editing.md",
    "agent/Planning-View.md",
    "agent/Clarification.md",
    "agent/Inspection.md",
    "agent/Materials.md",
    "agent/Material-Reviews.md",
    "agent/Delivery-Workflows.md",
    "agent/Automatic-Refresh.md",
    "agent/Provider-Probes.md",
    "agent/Session-Limits.md",
    "agent/Backup-and-Restore.md",
    "agent/Storage-Migrations.md",
    "agent/Installation.md",
    "agent/Evaluation.md",
    "agent/Grounding.md",
    "tests/README.md",
];
pub(crate) const FOLDERS: &[&str] = &[
    "00_Governance",
    "01_Sources",
    "02_Domain",
    "03_Systems",
    "04_Requirements",
    "05_Backlog",
    "06_Delivery",
    "07_Decisions",
    "08_Verification",
    "09_Operations",
    "80_Templates",
    "90_Agent",
    ".agents",
];

pub(crate) fn readable_knowledge(relative: &str) -> bool {
    if crate::claims::reserved(relative) {
        return false;
    }
    FOLDERS.contains(&relative.split('/').next().unwrap_or(""))
        || GUIDES.contains(&relative)
        || matches!(
            relative,
            "AGENTS.md"
                | "README.md"
                | "HOME.md"
                | "References.md"
                | "tools/README.md"
                | "CONTEXT-MAP.md"
                | "index.md"
                | "log.md"
        )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Category {
    Project,
    RunArchive,
    RootDocument,
    AgentDocument,
    ToolResource,
    Parent,
    Other,
}

impl Category {
    pub(crate) fn of(path: &Path) -> Self {
        let first = path.iter().next().and_then(OsStr::to_str).unwrap_or("");
        let parent = path.parent();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if path.starts_with(RUN_ARCHIVE) {
            Self::RunArchive
        } else if FOLDERS.contains(&first) {
            Self::Project
        } else if parent == Some(Path::new(""))
            && (name.ends_with(".md") || name.ends_with(".canvas"))
        {
            Self::RootDocument
        } else if parent == Some(Path::new("agent")) && name.ends_with(".md") {
            Self::AgentDocument
        } else if path == Path::new("tools/README.md")
            || (path.starts_with("tools/locales") && path != Path::new("tools/locales"))
        {
            Self::ToolResource
        } else if matches!(path.to_str(), Some("agent" | "tools" | "tools/locales")) {
            Self::Parent
        } else {
            Self::Other
        }
    }

    pub(crate) fn in_project_backup(self) -> bool {
        matches!(
            self,
            Self::Project
                | Self::RunArchive
                | Self::RootDocument
                | Self::AgentDocument
                | Self::ToolResource
        )
    }

    // Cold archives are inspected separately with identity and checksum verification.
    pub(crate) fn visit_for_references(self) -> bool {
        matches!(
            self,
            Self::Project
                | Self::RootDocument
                | Self::AgentDocument
                | Self::ToolResource
                | Self::Parent
        )
    }
}

pub(crate) const WITHDRAWAL_ARCHIVE: &str = "07_Decisions/Snapshots/Question-Withdrawals";

pub(crate) fn excluded_document_component(name: &OsStr) -> bool {
    matches!(
        name.to_str(),
        Some("Assets" | "Snapshots" | "Baselines" | "Inbox" | "Extracted" | "__pycache__")
    )
}

pub(crate) fn visits_document_entry(path: &Path, regular_file: bool) -> bool {
    if path.as_os_str().is_empty() {
        return true;
    }
    match Category::of(path) {
        Category::Project => !excluded_document_component(path.file_name().unwrap()),
        Category::RootDocument => regular_file && path.to_str().is_some_and(readable_knowledge),
        Category::Parent | Category::Other | Category::AgentDocument => {
            matches!(path.to_str(), Some("agent" | "tests"))
                || path.to_str().is_some_and(|p| GUIDES.contains(&p))
        }
        Category::RunArchive | Category::ToolResource => false,
    }
}

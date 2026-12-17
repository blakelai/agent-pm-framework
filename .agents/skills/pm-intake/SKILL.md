---
name: "pm-intake"
description: "Import source materials and review provenance when new text, images, PDFs or Office files arrive."
---

# Material intake and evidence

Use the complete Vault three levels above this file.

**Inputs**

Operator-supplied materials in `01_Sources/Inbox/` and their permitted analysis scope.

**Outputs**

Source notes, EVD claims, extraction/review gaps.

By default run `pm-agent --vault . pm intake` from the Vault root (in native Chat use `pm` with command `intake` and empty args). Inspect the per-file result and extraction gaps. Placement receipts record source intake only. Keep claims pending until reviewed independently.

Follow the Vault’s [project authoring contract](../../../AGENTS.md#project-authoring). Apply the [Playbook](../../../90_Agent/Playbooks/01-Intake.md).

# PM Agent end-to-end scenarios

Run these fictional brownfield handover and greenfield inception cases with a separately installed `pm-agent` v0.1.6 executable. Use a fresh Vault for each case.

Give the agent only [participant/](participant/README.md). Start with the selected case’s `START.md` and import that case’s Inbox. The brownfield case also supplies a small local code and Wiki fixture.

The [operator runbook](operator/OPERATOR-ONLY.md) contains the answers, scoring rules and replay instructions. Keep the operator directory outside the Vault and the model’s workspace. Both directories include manifests for checking the original fixture bytes.

For a third case, start with the [in-progress community-center equipment loan project](scenarios/inflight-equipment-loans/participant/START.md). It covers delivery progress, a change to the reservation period, and two engineering requests. Operators can [seed a disposable Vault and replay the fixed-response CLI checks](scenarios/inflight-equipment-loans/operator/README.md) on the pinned v0.1.7 candidate. Share only the participant materials with the agent.

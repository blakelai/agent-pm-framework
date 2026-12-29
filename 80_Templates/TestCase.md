---
id: "TC-NEW"
version: 1
type: "testcase"
covers_ac: []
owner: null
basis: []
language: "en"
doc_status: "draft"
workflow_status: "draft"
title: "Test case"
---

# Test case

## Purpose and covered acceptance criteria

List exact IDs in `covers_ac`, e.g. `["PBI-PRINT#AC-01"]`. Cite the current positive-version PBI. On a manual draft, verify the PBI’s saved bytes and record its Vault path and SHA256 in `sources`. The agent manages this pin on reviewed writes. Derive the requirement from its AC mapping.

## Preconditions, data and environment

## Given, when and then

For provisional design use title Test case. Bind each instruction to its reviewed AC. Replace the example ID and remove the instructions before saving.

[before PBI-PRINT#AC-01]
[act PBI-PRINT#AC-01]
[compare PBI-PRINT#AC-01]
[audit PBI-PRINT#AC-01]

Compare checks the initial and final states. Audit checks the intervening event history when the criterion forbids an event. Equal totals alone can hide offsetting changes. Use `[verify PBI-PRINT#AC-01]` for a direct expectation. Record new decisions upstream first.

## Evidence and pass/fail criteria

A case design is not an execution result. Create a separate Test-Run with the frozen execution scope and inspectable execution evidence.

---
type: "test_run"
id: "RUN-TEST-NEW"
result: null
cases: []
requirement_versions: []
execution_scope: {}
executed_at: null
executed_by: null
environment: null
build: null
evidence: []
simulation: false
language: "en"
title: "Test execution record"
---

# Test execution record

## Executed scope and exact requirement versions

At execution run `pm-agent --vault PATH pm execution-scope --case TC-PRINT --build BUILD-ID --evidence PROOF-ID`. Repeat flags for cases with the same result and for additional proof records. Copy cases, build, evidence, requirement_versions and the inline JSON execution_scope into the record. Preserve the actual actor, environment, time, observed result and evidence separately. Never backfill an old execution from current documents.

## Environment, build, actor and time

## Observed results and evidence

## Defects, limitations and follow-up

Create a project record only for an actual execution or a labeled simulation. Set result to passed, failed or blocked from the observed outcome. Record the blocker for a blocked attempt. For a planned test, use a [test case](TestCase.md). Set simulation to true for a rehearsal.

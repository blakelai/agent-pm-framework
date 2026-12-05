---
type: "Reference"
language: "en"
title: "Integration design review"
generated: {"by": "agent:codex", "at": "2026-12-05T08:12:02+08:00"}
---

# Integration design review

## Boundaries and contracts

Identify each repository or external system's owner, deployed version, interface and evidence. Map caller and callee responsibilities, authentication, authorization, data classification, identifiers, field mapping, validation and schema compatibility.

## State transitions and recovery

Trace normal execution, rejection, retry, duplicate delivery, timeout with unknown outcome, partial success, compensation and manual recovery. Locate verified contracts for idempotency scope and retention, or label explicitly proposed behavior. Keep timeout outcomes unknown until confirmed.

## Operations and verification

Inspect observability, reconciliation, audit records, throughput, latency, rate limits, availability, retention and recovery objectives. Record test environments and data, contract-test evidence, external readiness dates and unresolved ownership. Place verifiable constraints in REQs and detailed interfaces in design contracts. Use Spikes for missing technical evidence.

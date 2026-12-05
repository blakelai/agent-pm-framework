---
type: "Reference"
language: "en"
title: "OKF authoring profile"
generated: {"by": "agent:codex", "at": "2026-12-05T08:12:02+08:00"}
---

# OKF authoring profile

This profile follows the [OKF v0.3 specification](https://github.com/open-knowledge-format/open-knowledge-format/blob/main/SPEC.md), released on 2026-11-18.

## Standard and local rules

Write each concept as UTF-8 Markdown with a YAML 1.2 mapping between exact `---` lines. Use unique keys and a nonempty string `type`. The local profile also requires `title` and uses `language` for authored project notes. The bundle-relative path without `.md` identifies the concept. The project `id` identifies its application record.

Use one topic per note with links to evidence and open decisions. Preserve existing metadata at every nesting level. Prefer `x-<producer>-<name>` for new OKF extensions. Use [Schema](../00_Governance/Schema.md) for project fields.

Working records use flat Properties. Write nested values as inline JSON, including `generated: {"by": "process:example", "at": "2026-12-04T00:00:00Z"}`. Exported bundles may use standard YAML block mappings. Native Skills keep their host metadata in the working Vault.

## Links and paths

Use standard Markdown links and URI-reference syntax. Resolve paths starting with `/` from the bundle root and other relative paths from the file's directory. Match case and percent-encode spaces and reserved characters as needed. Preserve external URIs and open local paths only within the bundle.

Apply the same rules to `resource`, `sources[].resource`, `computation`, `executor.resource`, `attester.resource` and `superseded_by`. A source may name a population or scope. Attribute claims with footnote labels matching `sources[].id`. Export remaps renamed attachments. For an unversioned or v0.2-and-older Vault, it tries the bundle root when a relative path field has no file-relative match.

## Provenance and lifecycle

Record `generated.at` for the last known meaningful change. Keep historical `verified` events and add one only after an actual check, with `by` and `at`. Use `human:<id>` for a human and the relevant convention for other actors. Use RFC 3339 with an offset. Date-only values mean midnight UTC.

Trust uses valid verification events at or after `generated.at`, or all valid events when it is absent. A current human event establishes human review. Other current events establish machine confirmation. With no current events, the concept is unverified.

Store project state in `doc_status`, `delivery_status` or `workflow_status`. OKF `status` defaults to `stable`. For a retirement or move, keep a deprecated note at the old path and use `superseded_by` when a replacement exists. Content is due for review at or after `stale_after`. Treat malformed deadlines as unknown.

## Bundle production and checks

- Use headed Markdown links in `index.md` and newest-first ISO date headings in `log.md`. Only the root index takes frontmatter among these reserved files. Declare `okf_version: "0.3"` there. Optional metadata includes title, description, extensions and a license as an SPDX expression or bundle path.
- Use `validate` for the working Vault and `okf-check` for bundle structure and optional-field guidance. Bundle checks skip dot-paths and warn when ordinary Markdown lacks a usable `type`. Unknown keys, unresolved links and absent optional fields are allowed. Apply the upstream rules when exposing trust or attestation.
- Use `okf-export` for a separate bundle with retained index metadata, resolved Wiki links, explicit project links and typed Skill documents. It copies raw Markdown, snapshots and baselines byte-for-byte under `.md.txt` where needed. Consult `export-map.json` for remapped paths and original snapshot manifests for captured hashes.

---
type: "Reference"
language: "en"
title: "OKF authoring profile"
---

# OKF authoring profile

This profile follows the [OKF v0.3 specification](https://github.com/open-knowledge-format/open-knowledge-format/blob/main/SPEC.md), released on 2026-11-18.

## Standard and local rules

An OKF concept is a UTF-8 `.md` file with a YAML 1.2 mapping between exact `---` delimiter lines. Use a nonempty string for `type` and unique YAML keys. OKF uses the bundle-relative path without `.md` as the concept identity. The framework's existing `id` remains an application identifier.

The local authoring profile requires `title` alongside `type`. Use clear headings, a short description when useful, and one coherent topic per document. Link evidence and open decisions and add `language` to authored project notes. Preserve existing metadata, including unknown keys at every nesting level. Prefer `x-<producer>-<name>` for new OKF extension keys. Keep established project fields documented in [Schema](../00_Governance/Schema.md).

## Links and paths

Use standard Markdown links in portable prose. Links and OKF path fields use URI references. Paths starting with `/` resolve from the bundle root. Other relative paths resolve from the file's directory. Match the target's case and percent-encode spaces and other characters that require escaping. Preserve external URIs. Treat paths outside the bundle as external without opening them through the local filesystem.

Apply these rules to `resource`, `sources[].resource`, `computation`, `executor.resource`, `attester.resource` and `superseded_by`. A `sources[].resource` may also describe a population or scope. For an unversioned or v0.2-and-older Vault, export tries a bundle-root lookup when a relative path field has no file-relative match. Export remaps fields that identify renamed attachments. To attribute a specific claim, use a Markdown footnote whose label matches a `sources[].id`.

## Provenance and lifecycle

Record `generated.at` for the last meaningful content change when its time is known. Add `verified` events only for actual content checks, with `by` and `at`. Use `human:<id>` for a person and use the relevant actor convention for a tool, team or process. Use RFC 3339 datetimes with offsets. OKF also accepts a date alone and interprets it as midnight UTC. Keep earlier verification events as history. A consumer derives trust from valid events at or after `generated.at`, or from all valid events when `generated` is absent. A current `human:` event gives human-reviewed status, current events from other actors give machine-confirmed status, and an empty set gives unverified status.

Keep project process state in `doc_status`, `delivery_status` or `workflow_status`. OKF `status` is optional and defaults to `stable`. For a retired concept, set `status: deprecated` and add `superseded_by` when a replacement exists. For a move, keep a deprecated note at the previous path so existing links still resolve. Use `stale_after` for a known review deadline. At or after that time the content is due for review. Treat malformed deadlines as unknown and avoid presenting the content as fresh.

## Bundle production and checks

- Reserve `index.md` for headed lists of Markdown links and `log.md` for change entries under newest-first ISO date headings. Only the root `index.md` may carry frontmatter. Declare `okf_version: "0.3"` there. Bundle `title`, `description`, `license` and extension keys are optional. Use an SPDX expression or a bundle path for `license` when licensing is known. Export retains the existing bundle metadata when it regenerates the index.
- Use `validate` for the working Vault's authoring, language and traceability checks. Use `okf-check` for v0.3 bundle structure. In a bundle, Markdown without a usable `type` is skipped with a warning, dot-paths are ignored, and unknown keys, broken links and absent optional fields are allowed. The bundle checker reports structure and selected field guidance. Consumers that surface trust or attestation apply the rules in the upstream specification.
- Use `okf-export` to create a separate knowledge bundle. It converts resolvable body Wiki links to Markdown and adds links for project relationships in metadata. It exports typed knowledge versions of native Skills. It copies raw source Markdown, snapshots and baselines with their bytes intact under `.md.txt` filenames and records path mappings in `export-map.json`. Use that map with snapshot manifests, which retain their original paths and hashes.

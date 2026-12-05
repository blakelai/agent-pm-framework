---
type: "Reference"
language: "en"
title: "OpenWiki integration"
generated: {"by": "agent:codex", "at": "2026-12-05T09:23:38+08:00"}
---

# OpenWiki integration

Register a repository and its local [OpenWiki output](https://github.com/langchain-ai/openwiki) with `repo-add`, then capture it with `sync`. The snapshot records revision, dirty state and SHA-256 hashes, and preserves file paths and Claims data. See [PM commands](../tools/README.md#native-pm-commands) for arguments.

| Information | Authoritative location |
|---|---|
| Implementation, tests and API contracts | Each source repository |
| System documentation and grounded Claims | The repository's OpenWiki output |
| Business goals, PRDs, PBIs and resource plans | This project workspace |
| Business terminology | Each bounded context's CONTEXT.md |
| Versions used for analysis | Immutable snapshots and evidence records |

## Scope and limitations

- Set `wiki_path` and `code_roots` explicitly. Resolve relative repository paths from the Vault. Supply an absolute path for a permitted repository elsewhere.
- `sync` captures existing files. It reports absent roots in `missing_roots` and can capture registered code when the Wiki output is absent. An active `.run.json` signals incomplete generation.
- Review captured, missing and skipped scope using the [snapshot limits](../tools/README.md#source-and-snapshot-limits). `.openwikiignore` accepts simple exclusions. Negation, escapes and character classes stop synchronization and require a scoped export.
- Verify Claims in OpenWiki and substantiate deployed behavior separately. Evidence freshness compares cited file hashes. Review new files, cross-file behavior and deployment changes through a fresh capture and analysis.

Use OpenWiki search to locate pages when available, then pin local evidence before citing them. Follow [document-first research](../tools/README.md#document-first-system-research) for implementation gaps and [Integration review](Integration-Review.md) for cross-system responsibilities and failure modes.

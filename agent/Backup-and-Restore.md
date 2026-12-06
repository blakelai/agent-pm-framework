---
type: "Reference"
title: "Project backup and restore"
language: "en"
---

# Project backup and restore

Use the operator CLI or the TUI Recovery panel to save and recover the working Obsidian Vault. Recovery is local Rust code and needs no model, MCP server, Python or Git. These operations are separate from the 19 Agent PM operations; they are not model tools. The standalone CLI also works when the original Vault and provider configuration are gone.

## TUI Recovery panel

In Browse, press F11, click Recovery in the top bar, or choose F11 Recovery from the document context menu. The panel is unavailable while an Agent or PM operation is running. Existing Chat input, session, model and usage remain unchanged.

| Control | Behavior |
|---|---|
| Alt+1 / Alt+2 / Alt+3 or click a tab | Select Backup / Check / Restore; paths are retained and session inclusion resets when changing operation |
| Tab / Shift+Tab or click a field | Select the archive path, restore parent, optional sessions checkbox or action |
| Space / Enter on the checkbox | Explicitly include saved sessions for this operation |
| Ctrl+S or click Review | Review the supplied backup destination, or check the selected archive before reviewing a restore |
| Ctrl+S or click Execute from review | Perform the reviewed write as a separate action |
| Esc / right-click | Return from review, close the idle panel, or request cancellation of running work |
| Wheel / PageUp / PageDown / scrollbar | Read the scope, review or result |

Enter absolute paths; the panel does not expand shell variables or `~`. Pasting a path never submits it. The backup destination must be a new archive outside the current Vault. The restore parent must already exist outside all project Vaults. The new directory is shown on completion; the app keeps the current Vault open. To recover without any working Vault, use the standalone CLI below.

Checks and writes run in one background worker. The panel holds its inputs fixed until the worker returns, retains the process writer lock, and blocks duplicate operations. Restore review records a canonical manifest hash covering paths, sizes, content hashes and runtime inclusion. Changed manifest content requires another check; every file is checked again during restoration. Checks establish integrity, not authenticity.

Cancellation is cooperative between bounded file/database steps and before publishing. The panel waits for the actual outcome and cleanup. A completed publication is reported as completed even if a cancellation arrived too late; cancellation never removes an already published backup or restored Vault. Normal panel/terminal teardown signals cancellation to an outstanding worker. Unsent Chat drafts are not part of the optional persisted-session snapshot.

## Create and verify

For CLI creation, close other PM Agent processes for this Vault. In the TUI, the background worker shares its existing writer lock. Pause edits in Obsidian or other editors for either interface. Choose an existing backup directory outside the Vault and a new filename:

```sh
pm-agent --vault /projects/example backup create --output /backups/example.pmbak
pm-agent backup check /backups/example.pmbak
```

Add `--include-sessions` to `backup create` to include the private SQLite runtime and verified cold session archives. The database must already exist; otherwise creation fails explicitly. It contains conversations, tool arguments/results, unresolved operations and any legacy document index rows. PM Agent rebuilds its active retrieval catalog from the restored Vault files. SQLite's online backup API captures committed WAL content consistently; copying a live database file alone is insufficient.

Creation obtains the normal workspace writer lock, inventories the supported scope, hashes each file and rechecks project bytes and inventory before publishing. A private temporary archive is published without overwriting any existing destination. An external editor does not participate in the lock: these checks reduce conflicts but do not create a transaction across all project files. Pause external editing for a coherent snapshot.

If a planning scenario application was interrupted, use `scenario recover` before creating a backup so the archive captures a consistent schedule. [Scenario recovery](Planning-View.md#compare-planning-scenarios)

`backup check` reads archive structure, limits, the manifest and every included file. It does not create runtime state or modify the archive. The JSON report contains the archive path, file count, total uncompressed bytes, format, session inclusion and canonical manifest SHA-256. A checksum proves correspondence with the supplied manifest, not authorship, business correctness or authenticity. SQLite schema/integrity checks also run when restoring sessions.

## Included scope

The versioned `project-knowledge-v1` scope is explicit:

| Included | Preservation |
|---|---|
| 00_Governance through 09_Operations, 80_Templates and 90_Agent | All files recursively, including the Framework version marker, source originals/extractions, captured repository/OpenWiki snapshots, immutable baselines, review history and operational Runs |
| .agents | Native Skills and their stored dependencies, unchanged |
| Root .md and .canvas files | Navigation, instructions and Obsidian canvas bytes |
| agent/*.md, tools/README.md and tools/locales/** | Application guides and project report catalogs |
| .pm-agent/runtime.sqlite3, with --include-sessions | Consistent SQLite snapshot, including pending and uncertain operations |
| .pm-agent/retention/sessions-v1, with --include-sessions | Verified session units with exact saved payloads and ordered tool outcomes |

Nested source files are preserved even when their names look like configuration or cache files. This is not secret detection or redaction. Project records and optional sessions may themselves contain sensitive content.

The root Git directory/history, application source/binaries/build output, development environments, arbitrary root attachments, Obsidian settings/plugins and private runtime configuration/probe observations are outside this scope. Model credentials and MCP/provider configuration in `.pm-agent/config.toml` are excluded. External registered repositories are not copied; only their captured Vault snapshots are included. Import arbitrary attachments into the source folders before relying on this backup.

Backups are private, unencrypted ZIP archives with a `manifest.json` and `vault/` entries. The manifest records the format, scope, application version, creation time, paths, byte counts and SHA-256 values. Keep archives in access-controlled storage appropriate for the project. On macOS/Linux, created archive/files use 0600 and restore directories use 0700. Original filesystem permissions, executable bits, extended attributes, empty directories and Git history are not preserved.

Limits are 20,000 files including optional runtime, 50 MiB per file, 1 GiB total uncompressed data, 8 MiB for the manifest and 16 MiB for the ZIP directory. Oversized inputs fail rather than silently producing a partial backup. Symlinks and special files in the included scope are rejected. Archive paths must be portable UTF-8 paths without traversal, control characters, backslashes or colons; duplicate/case-colliding names are rejected. The format does not accept ZIP64, multipart archives or ZIP comments.

## Restore independently

Use a trusted backup and an existing parent directory outside all project Vaults:

```sh
pm-agent backup restore /backups/example.pmbak --parent /projects
pm-agent backup restore /backups/private.pmbak --parent /projects --include-sessions
```

The command does not require `--vault` or a provider configuration. It creates a unique private child of the parent and returns that path only after file verification and, when requested, runtime database checks. It never overlays an existing Vault. Ordinary failures remove the staging directory. A hard process termination can leave a private staging directory; discard it and repeat recovery rather than treating it as a completed restore.

Session restoration is opt-in even when the archive contains sessions. Every archived file is hash-checked regardless of this choice. A request to restore sessions from a project-only archive fails. Pending tool ledger entries and request observations remain historical: restoration never retries, resolves or replays them.

After success:

1. Open the reported path in Obsidian. Use a separately installed/built PM Agent binary; this archive does not distribute the application.
2. Run `pm-agent --vault RESTORED_PATH pm validate` and inspect the findings. Integrity does not imply complete requirements or release readiness.
3. Reconfigure the local provider/MCP settings and credential environment through the existing [setup procedure](README.md). Review recorded external repository paths and custom Skill dependencies before using them on another computer.
4. Inspect restored sessions before resuming. Existing [reconciliation rules](README.md#clarification-recovery-and-persistence), Skill fingerprint checks and provider-profile rules still apply. No external operation has been authorized by the restore.
5. Initialize Git separately if sharing the recovered project is required.

## Reviewed history retention

Run these operator commands from a local Vault. Close other PM Agent writers and pause external editing while applying or recovering a batch. Retention runs only when invoked. Choose the age, count or byte limits for each operation.

| Scope | What the policy measures | Result of apply |
|---|---|---|
| `runs` | Active shared Run Markdown | Publish exact Markdown under `90_Agent/Run-Archive-v1` and monthly pages under `90_Agent/Run-Indexes`. Verify the copy before removing the active path. |
| `sessions` | UTF-8 bytes of session IDs, timestamps, saved payloads and ordered ledger fields | Publish one private v1 unit per selected session, verify both payload and ledger digests, remove their rows in one transaction, then vacuum and truncate the WAL. |
| `run-archives` or `session-archives` | Exact cold file bytes, count, and age since archival | Expire the reviewed copies and refresh affected Run indexes. Subsequent recovery of an expired copy requires a separate backup. |

For example, preview a policy for completed review-stage Runs older than 90 UTC calendar days, then supply its `review_sha256` with the same options. Replace `REVIEW_HASH` with the returned value.

```sh
pm-agent retention preview runs --stage review --older-than-days 90
pm-agent retention apply runs --stage review --older-than-days 90 --expect REVIEW_HASH
pm-agent retention preview sessions --max-count 100 --max-bytes 52428800
pm-agent retention preview session-archives --older-than-days 365
```

Age selects records strictly before the cutoff date. Count and byte limits add the oldest eligible records until both limits are met or only held records remain. Run time comes from the recorded timestamp, paired session or file modification time. Each preview shows exact destinations, digests, selected logical bytes, held bytes and remaining pressure. Physical SQLite size includes the database and WAL/SHM files. Free space reclaimed depends on the other rows and SQLite page allocation. Archival moves evidence to cold storage on the same filesystem. Expiry has its own review.

Nonterminal sessions, open goals or questions, pending approvals and draft previews, orphan calls and uncertain outcomes stay active. A boolean `retention_hold` or `audit_hold` on a record protects it. Repeat `--hold ID` for additional pins applicable to that operation. The reference check reads the catalog, other project Markdown, JSON, canvas and text evidence, and live and archived session history. It conservatively treats an explicit record ID or path as a pin. Use an explicit hold for dependencies known only outside the Vault. Shared indexes contain short excerpts from the shared Run, grouped by month and stage with up to 100 links per page. Search them with `search --scope runs`.

```sh
pm-agent retention inspect runs RUN_ID
pm-agent retention inspect sessions SESSION_ID
pm-agent retention restore sessions SESSION_ID
pm-agent retention restore runs RUN_ID
pm-agent retention recover
```

Inspection verifies the archived bytes and, for a session, displays its private payload and ordered calls. Use `--sha256 DIGEST` on inspect or restore to choose among distinct versions of an ID. Restoration preserves the original path or session ID and timestamp, approved grants, saved checkpoints, provider history and recorded outcomes. An identical live copy satisfies a retry. A conflict requires resolving the active version first. The cold copy stays available until a separately reviewed expiry.

A private journal binds the policy, selected IDs and content hashes before the first copy. After interruption, ordinary writers wait for `retention recover`. Recovery verifies available copies and rechecks eligibility and references before completing the reviewed work. `retention recover --stop` stops further removals and preserves completed steps and published copies. The stop report identifies any index that still needs attention. Project-only backups include shared Runs and indexes. Use `--include-sessions` on both backup and restore to recover the private units and runtime together.

## Compatibility boundary

This release reads `pm-vault-backup-v1` and `pm-vault-backup-v2` with `project-knowledge-v1`. Creation uses v2 when including cold private session files. Backups without those files retain v1 compatibility. Runtime snapshots must use the recognized original unversioned schema or version 1; unknown formats, scopes, schema versions and unsupported database objects fail explicitly. Restore preserves the archived runtime version. The [storage migration procedure](Storage-Migrations.md) safely adopts the known legacy schema when that runtime is subsequently opened or explicitly migrated. The manifest retains the writing application version; arbitrary historical and future versions are not supported. Local migration safety copies are excluded from project archives.

An [OKF export](../90_Agent/OKF-Profile.md) remains a knowledge distribution with transformed links and typed Skill representations. Recovery preserves working Vault bytes and native Skill adapters. Neither artifact replaces off-device storage or an exercised recovery procedure.


---
type: "Reference"
title: "Native packages, installation and release preparation"
language: "en"
---

# Native packages, installation and release preparation

The first prebuilt targets are macOS Apple Silicon and Linux x86_64, as selected by the project owner. Packages contain the native executable, a clean Obsidian starter, configuration example, guides, local installer, package metadata and checksums. Running the application requires no Rust compiler or Python. Git remains optional for source-repository revision capture.

## Package availability and platform checks

The Native packages workflow builds and checks each target independently. Pull requests and manual workflow runs produce downloadable GitHub Actions artifacts. The outer artifact download contains a platform ZIP and its `.sha256` file. These are build artifacts, not automatically published releases.

| Package target | Native build and package verification |
|---|---|
| aarch64-apple-darwin | macOS 15 Apple Silicon runner |
| x86_64-unknown-linux-gnu | Ubuntu 22.04 x86_64 runner, glibc environment |

These are exercised environments, not certification of every OS version or Linux distribution. Intel Macs, Linux ARM64 and musl/Alpine packages are outside this first matrix. GitHub's [runner reference](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) identifies available native architectures. The installer rejects a package for a different host architecture.

The macOS package is not Developer ID signed or notarized. Follow your organization's execution policy; building from reviewed source remains available. The installer does not alter quarantine or operating-system security settings. Installer prerequisites are Bash, standard Unix file utilities and either `shasum` or `sha256sum`; ZIP extraction additionally needs `unzip` or an equivalent archive application.

## Verify and install

Download the ZIP and checksum from the same trusted workflow run or reviewed release. Replace PACKAGE below with the full basename, such as `pm-agent-VERSION-REVISION-aarch64-apple-darwin`. Check that the run's revision is the intended code before executing anything.

```sh
# macOS: run in the directory containing both downloaded files.
shasum -a 256 -c PACKAGE.zip.sha256
# Linux alternative:
sha256sum -c PACKAGE.zip.sha256

unzip PACKAGE.zip
cd PACKAGE
bash install.sh --prefix "$HOME/.local"
"$HOME/.local/bin/pm-agent" --version
```

Use one checksum command for your host. A checksum detects changed bytes; it does not authenticate the publisher. The installer also checks all packaged file hashes before installation and after staging. It performs no download, asks for no elevated privilege and does not edit shell startup files. Add the prefix's `bin` directory to PATH yourself if desired.

The prefix must be an absolute physical path with no symlink components. On macOS, temporary paths may use `/var` or `/tmp` aliases; use `pwd -P` in their existing parent to obtain a physical path. Spaces in the prefix are supported. An existing unmanaged `bin/pm-agent`, linked package paths, a different payload using the same release ID, or a modified installed release causes an explicit failure.

Each release is stored under `PREFIX/lib/pm-agent/VERSION-FULL_REVISION-TARGET`. `PREFIX/bin/pm-agent` is a relative symlink to the active release. Installation uses a local directory lock and activates the verified binary by renaming a staged symlink. Reinstalling identical bytes is safe. An interrupted process can leave `.install-lock` or a staging directory under the installation; confirm that no installer is running before removing that exact leftover path. Existing release directories are retained.

## Start a project

Run the executable against a new project path. It publishes the starter built into the binary and requires no existing Vault, Git, network, or model. The parent directory must exist. An empty destination is accepted when you run from another directory. On Unix, initialization preserves its existing mode, owner and group. Preparing a previously missing destination inherits the parent directory’s permissions. Replacing an existing empty destination requires a directory without extended ACLs and a parent without inheritable ACLs.

```sh
project="/absolute/projects/new-project"
pm-agent --vault "$project" vault init
pm-agent --vault "$project" pm validate
pm-agent --vault "$project" tui
```

Open the new directory in Obsidian and follow [Project setup](../00_Governance/Project-Setup.md). `PROJECT_SETUP` is expected until real project inputs are supplied. Set the document language and configure the provider separately using [application setup](README.md). Model IDs in the example configuration are blank.

Initialization creates the standard project directories, including those whose only initial file is an empty `.gitkeep` placeholder. The placeholders are initialization seeds and fall outside the Vault upgrade inventory.

The starter contains tracked framework documents, native Skills, locale catalogs, guides and four initial Obsidian settings files. The root Vault instructions are included. The package retains the same starter as a separate directory for inspection. Its scope excludes runtime state, secrets, workspace-specific Obsidian files, Git history, source repositories, application source/build output and development test implementations. The test guide is retained for documentation links. Source-build instructions apply to a full repository checkout.

## Upgrade a Vault

Install the executable that provides the desired Framework version. The binary, package and bundled starter use the Cargo package version. Format-2 Vault markers also pin the managed inventory with an independent SHA-256. Format-1 markers retain their original hash identity. The upgrade source is the Framework built into the running executable.

**Before applying a Vault upgrade from 0.1.0 to 0.1.1**, close other writers, pause edits, and create and check a pre-upgrade project backup outside the Vault. Keep it if you may need 0.1.0 again. Applying the upgrade writes a format-2 marker even when every managed file stays unchanged. With that marker, 0.1.0 reports `version_unavailable` from `vault status` (exit 0) and rejects `vault upgrade`. See the rollback steps below. [Backup and restore](Backup-and-Restore.md)

```sh
pm-agent --vault "$project" vault status
pm-agent --vault "$project" vault upgrade
pm-agent --vault "$project" vault upgrade --apply --expect PLAN_SHA256
```

Preview reports each managed path as added, updated, removed, unchanged, preserved, or conflicting. In an unversioned Vault, exact file matches with known earlier starters help identify likely source revisions. Mixed or customized Vaults can have multiple candidates or none. Only recognized historical bytes qualify for replacement or removal. A path missing from an unversioned Vault can be added automatically when the identified candidates also lacked that path.

Review conflicting files with the project owner. Use the interactive review to accept, edit or retain a file. For non-interactive approval, resolve conflicts with explicit overrides or prepare a fresh preview after changing local bytes. See [Reviewing managed changes offline](#reviewing-managed-changes-offline).

Upgrade only manages the paths listed in the Framework release manifests. The project charter, language settings, planning inputs, records, source materials, baselines, Obsidian preferences and runtime database are outside its write scope. It does not run the SQLite migration. Pause external editors and close PM Agent writers before applying the preview. The command retains affected files and their access metadata in a private record under `.pm-agent/vault-upgrades/` and checks for new validation errors before recording the new version. On Unix, replacing or recovering an existing file preserves its mode, owner and group. A change to reviewed permissions requires a fresh preview. On Linux and macOS, Vault lifecycle commands check native ACLs before replacing paths. Upgrade previews list paths that require manual migration under `acl_blockers` when they have an extended ACL, would inherit an ACL, or cannot be checked reliably. The entire upgrade stops before writing managed files if a path is blocked. Existing project validation errors are reported and allowed if the upgrade introduces none.

If an upgrade is interrupted, use the same executable to run `pm-agent --vault "$project" vault recover`. It rolls back an incomplete change or finalizes a committed upgrade. Recovery stops on external edits or ACL changes that would make it unsafe to replace or remove an affected path. Back up the whole project separately when you also need recovery for unrelated project data or sessions. [Backup and restore](Backup-and-Restore.md)

## Upgrade, return to an older binary, or remove

To update the executable, verify the new archive and run its installer with the same prefix. Use [Vault upgrade](#upgrade-a-vault) separately to update a working project's Framework files.

To return to a retained binary, run that release's own `install.sh --prefix SAME_PREFIX`. It verifies the retained bytes and switches the active symlink. This changes the executable only; it does not reverse schema adoption or restore documents. Check [storage compatibility](Storage-Migrations.md) before opening saved data with another version. For 0.1.0 lifecycle commands, restore your **pre-upgrade** backup with `pm-agent backup restore /backups/before-upgrade.pmbak --parent /existing/restore-parent`. Choose a parent outside all Vaults. Use the restored directory printed by the command and run the retained 0.1.0 binary's `--vault RESTORED_PATH vault status` before resuming work. The restored copy reflects the backup date. Keep the upgraded Vault separately for later changes. If you have no pre-upgrade copy, continue using the compatible newer binary on the upgraded Vault. Hand-editing or deleting its marker is unsupported.

To remove the command, inspect `PREFIX/bin/pm-agent` and remove it only if it points into this installer-managed release directory. Retained releases can then be removed explicitly when no process uses them. Project Vaults and private runtime data remain separate. Automatic release cleanup and automatic updates are not implemented.

## Build and prepare a release

Maintainers build from a clean committed framework checkout on each supported native host. Cargo's locked version is the application version; the package metadata separately records the framework commit and exact binary SHA-256. The packager checks the supplied binary's native file header and reported version. The CI workflow builds that binary from the same checkout; a manually supplied binary is the maintainer's responsibility, not a provenance attestation.

```sh
cargo build --manifest-path agent/Cargo.toml --locked --release --bin pm-agent --example package
mkdir -p /absolute/output/packages
agent/target/release/examples/package --binary "$PWD/agent/target/release/pm-agent" --output /absolute/output/packages
bash agent/distribution/check.sh /absolute/output/packages/PACKAGE.zip
```

The output directory must already exist outside the checkout. Existing artifact names are never overwritten. The smoke check verifies the archive, installs and reinstalls into a disposable prefix, and checks that the installer rejects a corrupted package copy while preserving the installed executable and active link. It then runs native commands against a starter created by the standalone executable, checks that it matches the packaged starter, discovers Skills, initializes versioned storage, and exercises backup/check/restore without provider configuration. CI uploads only the ZIP/checksum pair after these checks succeed.

Each protected main push that integrates one PR creates a lightweight `vVERSION` tag at that event's commit. The workflow validates Cargo, the lockfile and offline history against the preceding main commit. Squash merges and merge commits use the previous main as their first parent. For a multi-commit rebase merge the workflow checks the linear push range and uses read-only GitHub PR metadata to verify a unique merged main PR with the same integration SHA and commit count. A batched or unverifiable range stops before tagging. If merge metadata is temporarily unavailable, rerun the original push workflow. Independent runs can finish out of order. Rerunning the same event verifies an existing tag; a conflicting target requires maintainer investigation. Rollout begins with the integration that installs the workflow. Earlier versions are never scanned or backfilled.

GitHub suppresses downstream tag-push workflows for tags created with the repository’s `GITHUB_TOKEN`. The automatic tag alone creates no release or packages. For an existing tag, dispatch **Native packages** at that exact tag (for example, `gh workflow run distribution.yml --ref vVERSION`). Verify the run SHA, both package jobs and their artifacts, then download the checked archives and checksums from that run. A maintainer can use `gh release create vVERSION --verify-tag --draft` with those explicit artifact paths to prepare a draft. The dispatch itself builds packages only. A maintainer-pushed canonical tag still triggers the existing build and draft workflow. Native packages also accepts the legacy spelling `pm-agent-vVERSION` when the version exactly matches the tagged build. Automatic tagging creates only the canonical spelling. Review checksums, licensing and platform support before any manual publication.


### Maintain Vault release inputs

`agent/framework/starter.tsv` is the explicit inventory shared by the executable and package. Mark reusable upgradeable content as `managed`. Mark initialization-only files as `seed` and pin their reviewed default SHA-256. Keep project data paths out of the managed inventory.

For **every PR merged into main**, including tests and documentation:

1. Fetch `origin/main` and update the branch with the current target. Choose a stable Cargo version above main (at least the next patch, or a new minor or major). Update the pm-agent entry in `agent/Cargo.lock` in the same PR.
2. Run `python3 agent/framework/release_history.py capture --base origin/main` from the repository root (Python 3.11+ and full Git history). Review and commit the generated index and historical blobs. Run the same command with `verify` before merging. A competing merge requires updating the branch, reallocating the version if needed, and recapturing the new target.
3. Require **Release version and offline history** in main's branch protection or ruleset, require branches to be up to date before merging, and disallow bypass/direct pushes. With a merge queue, require the same check on the merge group and use one PR per group. CI checks the candidate against fetched main at execution time. The merge-time protection closes the race between a successful check and the next merge. Repository administrators configure these settings. No version bump is made after merge.

`pm-agent vault history` works offline even outside a Vault. It lists the current manifest and up to ten previous main baselines in chronological order. Each history entry records its source commit, Cargo version, managed paths and digests. `pm-agent vault history --version VERSION --path MANAGED_PATH` returns the exact bytes as Base64 plus their SHA-256. Future diff tools can use this read-only interface. Two releases may have the same managed-content digest. A version-only upgrade records the reviewed marker and leaves managed file bytes and local edits in place.

Capture reconstructs each retained manifest from its committed starter inventory and actual Git bytes. Current managed assets supply matching historical blobs. Other required blobs are stored once by SHA-256 in `agent/framework/history/blobs/`; capture prunes unreferenced blobs. The initial 0.1.0 baseline identifies the exact pre-transition main checkout. Earlier 0.1.0 builds did not identify their managed content by package version alone. Historical hash-only markers in `agent/framework/releases.json` still support upgrade recognition; they are not advertised as recoverable versioned source bytes. `agent/framework/legacy.tsv` continues to recognize unmarked starters. Complete a pending upgrade using its originating binary before changing versions.

### Reviewing managed changes offline

Run `pm-agent --vault PATH vault upgrade` to inspect each proposed local-to-candidate diff, file hashes, and the plan hash. For a verified version in the executable's history window (up to ten previous versions), independent line edits merge against the exact upstream base. Overlapping edits, add/add and edit/delete conflicts require a choice. For a conflict the displayed candidate is upstream. When verified text changes overlap, Edit opens a separate working copy showing local (ours), base (original), and upstream (theirs). Resolve all conflict delimiters before reviewing the edited candidate. A recognized format-1 marker can use this merge when its complete managed inventory matches a verified archived baseline. No Git executable or network is required.

Use `vault upgrade --apply` in a terminal. Accept the displayed candidate with **y**, retain the current file or its absence as an intentional local override with **n**, or use **e** to edit a private temporary copy. Set VISUAL or EDITOR to one executable path (a wrapper can supply editor arguments). Exit the editor, inspect the resulting diff and choose again. For a proposed deletion, editing starts with the current bytes. **q**, EOF, or declining the final plan cancels before installation. The marker advances on acceptance, including when a file is kept; there is no defer operation. The final confirmation requires typing **yes**. Outside a terminal use the preview's `--apply --expect HASH` with the same options; repeat `--keep PATH` in both commands for intentional overrides.

For an unmarked Vault without a verified legacy match or an intact but out-of-window older semantic version, explicitly preview `vault upgrade --reset-managed`. Review with `vault upgrade --reset-managed --apply`, or supply that preview's hash. Reset considers only paths in the current managed inventory. Project records, settings, seeds, sessions and unidentified former paths stay outside it. Downgrades and malformed or inconsistent known version markers require separate investigation. Supported hash-only releases and recognized legacy inputs retain their conservative classification. The existing backup, access checks, validation and recovery workflow applies to reviewed edits and resets.

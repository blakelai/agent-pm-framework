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

The starter includes a local `.gitignore` for private runtime state and environment files. Before the first commit, check that `.pm-agent/`, `.env`, and credential-bearing `.env.*` files are ignored.

Open the new directory in Obsidian and follow [Project setup](../00_Governance/Project-Setup.md). `PROJECT_SETUP` is expected until real project inputs are supplied. Set the document language and configure the provider separately using [application setup](README.md). Model IDs in the example configuration are blank.

The starter contains framework documents, native Skills, locale catalogs, guides and the root Vault instructions. The package retains the same starter as a separate directory for inspection. Its scope excludes runtime state, secrets, Obsidian settings, Git history, source repositories, application source/build output and development test files. Source-build instructions apply to a full repository checkout.

## Upgrade a Vault

Install the executable that provides the desired Framework version. Vault version IDs are derived from the bundled managed paths and file hashes, independently of the executable's version. The upgrade source is the Framework built into the running executable.

```sh
pm-agent --vault "$project" vault status
pm-agent --vault "$project" vault upgrade
pm-agent --vault "$project" vault upgrade --apply
```

Preview reports each managed path as added, updated, removed, unchanged, preserved, or conflicting. In an unversioned Vault, exact file matches with known earlier starters help identify likely source revisions. Mixed or customized Vaults can have multiple candidates or none. The preview classifies known historical bytes as eligible for replacement or removal. A path missing from an unversioned Vault can be added automatically when the identified candidates also lacked that path.

In an interactive terminal, `--apply` without `--expect` asks about each overwrite, removal, or conflict, including whether to restore a file that was deleted locally. Enter `y` to accept the bundled change, `n` or Return to preserve the local state, or `q` to cancel the entire upgrade. Conflict-free additions are applied automatically. PM Agent collects all answers and checks that the files still match the reviewed plan before applying any changes. To inspect the bundled contents first, initialize a separate empty Vault with the same executable.

For an exact-plan upgrade, review the preview and pass its `plan_sha256` to `vault upgrade --apply --expect PLAN_SHA256`. This mode never prompts and is required outside an interactive terminal. Repeat `--keep PATH` in both commands for each conflict whose local state you want to preserve. To adopt bundled contents for a conflict without a terminal, copy the reviewed file from a separately initialized starter into the project, then preview again.

The starter copies entries marked `seed` at initialization. Vault upgrades leave those files under local control, including files that earlier releases managed.

Upgrade only manages the paths listed in the Framework release manifests. The project charter, language settings, planning inputs, records, source materials, baselines, Obsidian preferences and runtime database are outside its write scope. It does not run the SQLite migration. Pause external editors and close PM Agent writers before applying the preview. The command retains affected files and their access metadata in a private record under `.pm-agent/vault-upgrades/` and checks for new validation errors before recording the new version. On Unix, replacing or recovering an existing file preserves its mode, owner and group. A change to reviewed permissions requires a fresh preview. On Linux and macOS, Vault lifecycle commands check native ACLs before replacing paths. Upgrade previews list paths that require manual migration under `acl_blockers` when they have an extended ACL, would inherit an ACL, or cannot be checked reliably. The entire upgrade stops before writing managed files if a path is blocked. Existing project validation errors are reported and allowed if the upgrade introduces none.

If an upgrade is interrupted, use the same executable to run `pm-agent --vault "$project" vault recover`. It rolls back an incomplete change or finalizes a committed upgrade. Recovery stops on external edits or ACL changes that would make it unsafe to replace or remove an affected path. Back up the whole project separately when you also need recovery for unrelated project data or sessions. [Backup and restore](Backup-and-Restore.md)

## Upgrade, return to an older binary, or remove

To update the executable, verify the new archive and run its installer with the same prefix. Use [Vault upgrade](#upgrade-a-vault) separately to update a working project's Framework files.

To return to a retained binary, run that release's own `install.sh --prefix SAME_PREFIX`. It verifies the retained bytes and switches the active symlink. This changes the executable only; it does not reverse schema adoption or restore documents. Check [storage compatibility](Storage-Migrations.md) before opening saved data with another version. Recover a supported backup into a separate Vault when required.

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

A maintainer-created `pm-agent-vVERSION` tag triggers the same two builds; the tag must match Cargo's version. After both package checks pass, the workflow creates a GitHub **draft** release containing their artifacts. Existing releases are not overwritten. Inspect the corresponding Framework checks, package results, licensing/distribution policy and platform requirements before publishing manually. This increment does not create a release tag, publish a release, assign a project license, configure signing credentials or establish business acceptance.

### Maintain Vault release inputs

`agent/framework/starter.tsv` is the explicit inventory shared by the executable and package. Mark reusable upgradeable content as `managed`. Mark initialization-only files as `seed` and pin their reviewed default SHA-256. Keep project data paths out of the managed inventory.

Before changing the managed inventory or its contents for a later release, initialize a temporary Vault with the prior published binary and add its `00_Governance/Framework-Version.json` object to `agent/framework/releases.json`. Retain the earlier manifests for supported upgrade paths and allow removal only for paths with exact known upstream bytes. `agent/framework/legacy.tsv` records supported starters from before Vault version markers were introduced.

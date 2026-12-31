# Repository Guidelines

## Development Scope

When changing ordinary Chat, tools, interaction or recovery, follow [Chat tool contract](Architecture-Decisions/Chat-Tool-Contract.md).

When changing legacy task identity, progress, completion or continuation, follow [Delegation and task continuity](Architecture-Decisions/Task-Runtime.md).

When changing document writes, revisions, versioning, review, validation or readiness, read [Document lifecycle and validation](Architecture-Decisions/Document-Lifecycle-and-Validation.md). Deviations require an explicit design decision and regression proof.

This file governs contributors working on the pm-agent application. Vault initialization excludes it. Use synthetic projects to test compatibility with Vault governance, settings, approvals and Run records.

## Project Structure & Module Organization

Start at `src/main.rs` for CLI wiring, `src/tui/` for terminal interactions and `src/evaluation/` for evaluation. Integration fixtures live in `tests/`. For packaging see `examples/package.rs` and `distribution/`.

## Build, Test, and Development Commands

From `agent/`, use Rust 1.96+ and a C toolchain:

```sh
cargo build --locked
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
target/debug/pm-agent --vault /path/to/test-vault tui
```

For framework compatibility, run `python3 -m pip install -r tests/requirements.txt` and `python3 -m unittest discover -s tests -v` from the repository root.

## Coding Style & Naming Conventions

Follow rustfmt and existing module boundaries. Update the relevant application guide or configuration example when its documented behavior changes.

## Testing Guidelines

Add regressions at the changed entry point. Use disposable Vaults, synthetic responses and loopback sockets for protocol tests. Follow CI for clipboard tests requiring an isolated display. Record Linux and macOS results separately when platform behavior matters.

## Commit & Pull Request Guidelines

Use an imperative subject. Describe the problem, change and observed checks. Link the issue and include a terminal capture for a visible UI change.

## Configuration & Test Data

Supply credentials through the environment. Keep private `.pm-agent/` state, build output and real project data outside commits.

For coding-host submissions and claim proofs, see [native document submission](../tools/README.md#native-document-submission).

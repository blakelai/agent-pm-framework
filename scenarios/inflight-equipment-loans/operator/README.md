# Operator instructions (keep separate from the participant)

1. From this scenario directory, keep `participant/` and `operator/` as siblings.
2. Build pm-agent from public PR 33 commit `8e7c18e978a16c0d54769fcd4f80400f5f0907e9` separately: `cargo build --locked --manifest-path agent/Cargo.toml --bin pm-agent`. Do not use your normal Vault.
3. Execute the reproducible native check with Python 3 and Git: `python3 operator/run_acceptance.py --pm-agent /path/to/pm-agent --work ./new-run --out ./results.json`. The work directory must not already exist. The runner writes only the new test directory and the selected output JSON. It uses a fixed-response provider bound to loopback, not a real model. Successful exit means the harness confirmed its assertions, including the expected product gaps. Inspect the outcomes, warnings and limitations before declaring any journey passed.
4. For a blind live-model follow-up, initialize a fresh work directory with `python3 operator/run_acceptance.py --pm-agent /path/to/pm-agent --work ./model-seed --seed-only`. Keep the seed and its synthetic repo on the same host and in place (the Vault's repo registration uses the local path). Hand off only copies of the Vault and the pinned synthetic repository plus the relevant participant request; re-register and refresh repository evidence if relocation is necessary. Never hand off the operator files or completed cases. Use a fresh disposable Vault for each engineering variant; start the change case from the valid completed case if you want to test retention of already completed work. Reveal the next request only at its specified stage.
5. Review `SCORECARD.md` in private. Use the locally generated `results.json` as concrete native evidence, not a substitute for actual blind-model observations.

No real vault, credentials, framework source, compiled binary, or connection settings are included. `results.json` identifies simulated outputs, native results and unfulfilled capability separately.

The recorded Linux run used fixed responses on the pinned commit. It exercised native CLI saves and validation. Neither live-model behavior nor TUI completion was tested.

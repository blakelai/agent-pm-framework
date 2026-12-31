# PM Agent offline scenarios

Fixture 5 exercises ordinary Chat with the packaged pm-agent 0.2.10 from [efb5a8d](https://github.com/blakelai/agent-pm-framework/commit/efb5a8d315ca5e078e34296183f6d104b3ed139a). Use a clean checkout, Python 3.10+, Git and a fresh output directory outside this tree. Run from the fixture root with PM set to the absolute path of the extracted bin/pm-agent. Keep the package intact for REVISION and SHA256SUMS checks.

```sh
OUT=$(mktemp -d)
python3 -B operator/preflight.py "$PM" "$OUT/setup" || exit 1
for protocol in responses chat_completions; do
  for variant in B-FULL G; do
    python3 -B operator/offline.py "$PM" "$OUT/$protocol-$variant" "$protocol" "$variant" || exit 1
  done
done
```

Each replay performs setup again, runs the packaged CLI with a loopback-only scripted author and reviewer, and records result.json after checking the saved Vault. Keep request files, raw trace.jsonl, setup record.json, saved bytes and final native reports private. Inspect failures in the corresponding output folder. A successful script verifies only these fixed interactions. Product execution, UAT, human semantic review and model capability require separate evidence.

Give only the chosen participant case to a participant. Keep the [operator runbook](operator/OPERATOR-ONLY.md), scripts, answers and reports outside the participant workspace. The test branch carries no framework implementation.

## Greenfield capacity defaults

After fresh Vault initialization the participant bootstrap applies G3 availability to four monthly periods ending at the June 28 pilot target. All role codes represent capacity slots. No work is assigned. Run `python3 -B operator/check_greenfield.py < "$OUT/responses-G/final-plan.json"` to compare native capacity with the five G3 demand ranges and exercise the negative controls. Keep this operator check outside the participant context.

## Historical replays

Fixture 4 at 5b8e2a635eff414361025a49b43ee72c1f7a7763 preserves the configured Greenfield replay and the earlier explicit Evidence IDs with framework 8693949. Check out that revision to reproduce those results.

Fixture 3 at 5526fdd71f06627967a69d52fffe09e3a0751e07 preserves the [unconfigured Greenfield result](reports/8693949/README.md). Use that checkout to reproduce the previous exit 2.

Fixture 2 at d1018b945bea5a06d88900799fec0ebef773741c targets framework 56ee574ed64297d41f65dc505a7a48eceae7bd88. Its original manifest pair is preserved under historical/d1018b9. Use that checkout for the old selected-create diagnostic. Replay fixture 1 at 5bad6f8dcfdc582e51c8859dfbe43cb7f0352ae6, including its separate paper-QA continuation.

For a third case, start with the [in-progress community-center equipment loan project](scenarios/inflight-equipment-loans/participant/START.md). It covers delivery progress, a change to the reservation period, and two engineering requests. Operators can [seed a disposable Vault and replay the fixed-response CLI checks](scenarios/inflight-equipment-loans/operator/README.md) on the pinned v0.1.7 candidate. Share only the participant materials with the agent.

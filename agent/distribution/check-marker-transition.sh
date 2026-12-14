#!/usr/bin/env bash
# Exercise the format-1 to format-2 transition with the retained 0.1.0 and candidate binaries.
set -euo pipefail
old=${1:?supply absolute path to the pre-transition pm-agent}
new=${2:?supply absolute path to the candidate pm-agent}
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
vault="$scratch/project"
archive="$scratch/before.pmbak"
marker="00_Governance/Framework-Version.json"
"$old" --vault "$vault" vault init >/dev/null
"$old" --vault "$vault" vault status | python3 -c 'import json,sys; assert json.load(sys.stdin)["status"]=="current"'
cp "$vault/$marker" "$scratch/original-marker"
"$old" --vault "$vault" backup create --output "$archive" >/dev/null
"$old" backup check "$archive" >/dev/null
plan=$("$new" --vault "$vault" vault upgrade | python3 -c 'import json,sys; print(json.load(sys.stdin)["plan_sha256"])')
"$new" --vault "$vault" vault upgrade --apply --expect "$plan" >/dev/null
cp "$vault/$marker" "$scratch/upgraded-marker"
"$old" --vault "$vault" vault status | python3 -c 'import json,sys; s=json.load(sys.stdin); assert s["status"]=="version_unavailable" and "content_sha256" in s["message"]'

if "$old" --vault "$vault" vault upgrade >"$scratch/error" 2>&1; then
  echo "Unexpected 0.1.0 upgrade success on format 2" >&2
  exit 1
fi
grep -Fq 'Invalid Vault version marker' "$scratch/error"
mkdir "$scratch/restores"
restored=$("$old" backup restore "$archive" --parent "$scratch/restores" | python3 -c 'import json,sys; print(json.load(sys.stdin)["path"])')
cmp "$scratch/original-marker" "$restored/$marker"
"$old" --vault "$restored" vault status | python3 -c 'import json,sys; assert json.load(sys.stdin)["status"]=="current"'
cmp "$scratch/upgraded-marker" "$vault/$marker"
"$new" --vault "$vault" vault status | python3 -c 'import json,sys; assert json.load(sys.stdin)["status"]=="current"'
echo 'Verified legacy refusal, separate restoration, and continued access to both Vaults.'

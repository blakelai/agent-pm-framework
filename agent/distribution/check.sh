#!/usr/bin/env bash
# Exercise the packaged executable and starter without a compiler, model, or configured Vault.
set -euo pipefail
[ "$#" -eq 1 ] || { printf '%s\n' 'Usage: bash check.sh /absolute/package.zip' >&2; exit 2; }
archive=$1
case "$archive" in /*) ;; *) printf '%s\n' 'Archive path must be absolute.' >&2; exit 2 ;; esac
parent=$(dirname -- "$archive")
name=$(basename -- "$archive")
if command -v sha256sum >/dev/null 2>&1; then
  checksum=(sha256sum)
else
  checksum=(shasum -a 256)
fi
(cd -- "$parent" && "${checksum[@]}" -c "$name.sha256")
scratch=$(mktemp -d)
scratch=$(CDPATH= cd -- "$scratch" && pwd -P)
trap 'rm -rf -- "$scratch"' EXIT
unzip -q "$archive" -d "$scratch/unpacked"
package="$scratch/unpacked/${name%.zip}"
prefix="$scratch/install with spaces"
bash "$package/install.sh" --prefix "$prefix"
bash "$package/install.sh" --prefix "$prefix"
binary="$prefix/bin/pm-agent"
test "$("$binary" --version)" = "pm-agent $(cat "$package/VERSION")"
active_link=$(readlink "$binary")
active_checksum=$("${checksum[@]}" "$binary")
cp -R "$package" "$scratch/corrupted"
printf '\nCorrupted package fixture.\n' >> "$scratch/corrupted/framework/agent/README.md"
if bash "$scratch/corrupted/install.sh" --prefix "$prefix" > "$scratch/tamper.log" 2>&1; then
  printf '%s\n' 'The installer accepted a corrupted package.' >&2
  exit 1
fi
cat "$scratch/tamper.log"
grep -Fxq 'Error: Package checksum validation failed.' "$scratch/tamper.log"
test "$(readlink "$binary")" = "$active_link"
test "$("${checksum[@]}" "$binary")" = "$active_checksum"
printf '%s\n' 'Corrupted package rejected; the installed executable and active link were preserved.'
# Exercise the binary with no adjacent release files or source checkout.
cp "$binary" "$scratch/pm-agent"
(cd "$scratch" && PATH=/nonexistent ./pm-agent --vault "$scratch/vault" vault init)
diff -r "$package/framework" "$scratch/vault"
"$binary" --vault "$scratch/vault" vault status
test ! -e "$scratch/vault/.pm-agent"
"$binary" --vault "$scratch/vault" storage inspect
test ! -e "$scratch/vault/.pm-agent"
"$binary" eval list
mkdir "$scratch/evaluations"
"$binary" --vault "$scratch/vault" eval prepare --case missing-inputs --output "$scratch/evaluations" --language en
for evaluation in "$scratch/evaluations/"pm-eval-*; do
  "$binary" eval inspect "$evaluation"
  test ! -e "$evaluation/vault/.pm-agent"
done
"$binary" --vault "$scratch/vault" pm validate
"$binary" --vault "$scratch/vault" skills
"$binary" --vault "$scratch/vault" sessions
"$binary" --vault "$scratch/vault" storage inspect
"$binary" --vault "$scratch/vault" backup create --output "$scratch/recovery.pmbak" --include-sessions
"$binary" backup check "$scratch/recovery.pmbak"
mkdir "$scratch/restored"
"$binary" backup restore "$scratch/recovery.pmbak" --parent "$scratch/restored" --include-sessions
test ! -e "$scratch/vault/.pm-agent/config.toml"
printf '%s\n' 'Package checks passed: checksum, install/reinstall, corruption rejection, native CLI, offline evaluation and Vault initialization, Skills, storage, backup and restore.'

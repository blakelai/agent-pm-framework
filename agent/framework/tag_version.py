"""Tag one protected main integration in its clean event checkout."""
import json
import os
import re
import subprocess
import sys

import release_history


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def remote_target(ref):
    listing = git("ls-remote", "origin", ref, ref + "^{}")
    refs = dict(line.split()[::-1] for line in listing.splitlines())
    return refs.get(ref + "^{}", refs.get(ref))


def verify_rebase(before, after):
    subprocess.run(["git", "merge-base", "--is-ancestor", before, after], check=True)
    span = f"{before}..{after}"
    count = int(git("rev-list", "--count", span))
    if count < 2 or git("rev-list", "--merges", span):
        raise ValueError("Expected a linear multi-commit rebase onto the previous main")

    repo = os.environ["GITHUB_REPOSITORY"]
    endpoint = f"repos/{repo}"
    rows = subprocess.check_output([
        "gh", "api", "--paginate", "--jq", ".[] | @json", f"{endpoint}/commits/{after}/pulls",
    ], text=True).splitlines()
    matches = [pr["number"] for pr in map(json.loads, rows)
               if pr["merged_at"] and pr["merge_commit_sha"] == after
               and pr["base"]["ref"] == "main" and pr["base"]["repo"]["full_name"] == repo]
    if len(matches) != 1:
        raise ValueError(f"Expected one merged main PR introducing {after}; found {matches}")
    pr = json.loads(subprocess.check_output(["gh", "api", f"{endpoint}/pulls/{matches[0]}"]))
    if (pr["merged"] is not True or pr["merge_commit_sha"] != after
            or pr["base"]["ref"] != "main" or pr["base"]["repo"]["full_name"] != repo
            or pr["commits"] != count):
        raise ValueError(f"Push {span} does not cover exactly merged PR #{matches[0]}")


def tag(before, after):
    if not all(re.fullmatch("[0-9a-f]{40}", sha) for sha in (before, after)):
        raise ValueError("Expected full event commit IDs")
    if git("rev-parse", "HEAD") != after:
        raise ValueError("Expected one main integration checked out at the event SHA")
    if git("status", "--porcelain", "--untracked-files=normal"):
        raise ValueError("Version tagging requires a clean event checkout")
    if git("rev-parse", "HEAD^1") != before:
        verify_rebase(before, after)
    version = release_history.run(before, capture=False)
    ref = f"refs/tags/v{version}"
    actual = remote_target(ref)
    if actual is None:
        # A concurrent rerun can create the tag between the lookup and push.
        result = subprocess.run(["git", "-c", "push.followTags=false", "push",
                                 "origin", f"{after}:{ref}"])
        actual = remote_target(ref)
        if actual is None:
            raise RuntimeError(f"{ref} absent after push (exit {result.returncode}); expected {after}")
    if actual != after:
        raise ValueError(f"{ref} points to {actual}; expected {after}")
    print(f"{ref} verified at {after}")


if __name__ == "__main__":
    tag(*sys.argv[1:])

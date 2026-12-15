"""Tag one protected main integration in its clean event checkout."""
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


def tag(before, after):
    if not all(re.fullmatch("[0-9a-f]{40}", sha) for sha in (before, after)):
        raise ValueError("Expected full event commit IDs")
    if git("rev-parse", "HEAD") != after or git("rev-parse", "HEAD^1") != before:
        raise ValueError("Expected one main integration checked out at the event SHA")
    if git("status", "--porcelain", "--untracked-files=normal"):
        raise ValueError("Version tagging requires a clean event checkout")
    version = release_history.run(before, capture=False)
    ref = f"refs/tags/pm-agent-v{version}"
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

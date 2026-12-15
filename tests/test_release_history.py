"""Exercise the same capture/verify entry point used by maintainers and CI."""
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "agent/framework/release_history.py"


class ReleaseHistory(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.git("init", "-q")
        self.git("config", "user.name", "Fixture")
        self.git("config", "user.email", "fixture@example.invalid")
        (self.root / "agent/framework").mkdir(parents=True)
        (self.root / "agent/framework/starter.tsv").write_text("managed\tA.md\nmanaged\tB.md\n")
        self.history = self.root / "agent/framework/history"
        self.write(0)
        self.commit()

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.root).decode().strip()

    def commit(self):
        self.git("add", ".")
        self.git("commit", "-qm", "fixture")
        return self.git("rev-parse", "HEAD")

    def write(self, patch):
        pkg = f'name = "pm-agent"\nversion = "0.1.{patch}"\n'
        (self.root / "agent/Cargo.toml").write_text("[package]\n" + pkg)
        (self.root / "agent/Cargo.lock").write_text("[[package]]\n" + pkg)
        for path in ["A.md", "B.md"]:
            (self.root / path).write_text(str(patch // 2))

    def guard(self, action, base="HEAD", *, valid=True):
        p = subprocess.run(["python3", SCRIPT, action, "--base", base], cwd=self.root,
                           capture_output=True, text=True)
        self.assertEqual(p.returncode == 0, valid, p.stderr)

    def test_window_deduplication_and_verification(self):
        for patch in range(1, 13):
            self.write(patch)
            self.guard("capture")
            self.guard("verify")
            self.commit()
        entries = json.loads((self.history / "index.json").read_bytes())
        self.assertEqual([e["release"]["version"] for e in entries],
                         [f"0.1.{i}" for i in range(2, 12)])
        blobs = self.history / "blobs"
        self.assertEqual({p.name for p in blobs.iterdir()},
                         {hashlib.sha256(str(i).encode()).hexdigest() for i in range(1, 6)})
        blob = next(blobs.iterdir())
        blob.write_bytes(b"damaged")
        self.guard("verify", "HEAD^", valid=False)
        self.guard("capture", "HEAD^")
        blob.unlink()
        self.guard("verify", "HEAD^", valid=False)

    def test_conflicting_or_stale_candidate(self):
        self.guard("capture", valid=False)
        self.write(1)
        self.guard("capture")
        main = self.commit()
        self.git("checkout", "-q", "HEAD^")
        self.write(1)
        (self.root / "different").touch()
        self.commit()
        self.guard("verify", main, valid=False)
        self.git("checkout", "-q", main)
        self.guard("capture", valid=False)
        self.write(2)
        (self.root / "agent/Cargo.lock").write_text('package = []')
        self.guard("capture", valid=False)

    def test_integrated_version_tags_on_bare_remote(self):
        with tempfile.TemporaryDirectory() as remote:
            self.git("init", "--bare", "-q", remote)
            self.git("remote", "add", "origin", remote)
            base = self.git("rev-parse", "HEAD")
            self.write(1)
            self.guard("capture")
            one = self.commit()
            self.write(2)
            self.guard("capture")
            two = self.commit()
            self.git("push", "origin", f"{two}:refs/heads/main")

            def tag(previous, integrated, valid=True):
                result = subprocess.run(
                    ["python3", "-B", SCRIPT.with_name("tag_version.py"), previous, integrated],
                    cwd=self.root, capture_output=True, text=True)
                self.assertEqual(result.returncode == 0, valid, result.stderr)
                return result.stderr

            first = "refs/tags/v0.1.1"
            second = "refs/tags/v0.1.2"
            self.git("checkout", "-q", one)
            tag(base, one)
            tag(base, one)
            self.assertEqual(self.git("ls-remote", "origin", first).split()[0], one)
            self.git("checkout", "-q", two)
            self.git("tag", "-a", "-m", "existing annotated tag", "v0.1.2", two)
            self.git("push", "origin", second)
            tag(one, two)
            self.assertEqual(self.git("ls-remote", "origin", second + "^{}").split()[0], two)

            self.write(3)
            self.guard("capture")
            three = self.commit()
            third = "refs/tags/v0.1.3"
            self.git("push", "origin", f"{one}:{third}")
            error = tag(two, three, valid=False)
            self.assertIn(one, error)
            self.assertIn(three, error)
            self.assertEqual(self.git("ls-remote", "origin", third).split()[0], one)

            self.write(4)
            self.guard("capture")
            (self.root / "agent/Cargo.lock").write_text("package = []")
            four = self.commit()
            self.assertIn("Cargo.lock", tag(three, four, valid=False))
            self.assertFalse(self.git("ls-remote", "origin", "refs/tags/v0.1.4"))
            self.assertFalse(self.git("ls-remote", "origin", "refs/tags/pm-agent-v*"))

    def test_multi_commit_rebase_requires_matching_merged_pr(self):
        import os
        with tempfile.TemporaryDirectory() as temp:
            remote = Path(temp) / "origin.git"
            self.git("init", "--bare", "-q", str(remote))
            self.git("remote", "add", "origin", str(remote))
            before = self.git("rev-parse", "HEAD")
            (self.root / "feature").touch()
            intermediate = self.commit()
            self.write(1)
            self.guard("capture", before)
            after = self.commit()
            self.git("push", "origin", f"{after}:refs/heads/main")
            repo = "fixture/project"
            stub = Path(temp) / "gh"
            stub.write_text("""#!/bin/sh
case "$*" in
  "api --paginate --jq .[] | @json repos/$GITHUB_REPOSITORY/commits/$AFTER/pulls") printf '%s' "$ROWS";;
  "api repos/$GITHUB_REPOSITORY/pulls/30") echo "$PR";;
  *) exit 1;;
esac
""")
            stub.chmod(0o755)
            base = {"ref": "main", "repo": {"full_name": repo}}
            summary = dict(number=30, merged_at="2026-01-01T00:00:00Z",
                           merge_commit_sha=after, base=base)
            detail = dict(merged=True, merge_commit_sha=after, commits=2, base=base)

            def invoke(pages, pr):
                return subprocess.run(
                    ["python3", "-B", SCRIPT.with_name("tag_version.py"), before, after],
                    cwd=self.root, capture_output=True,
                    env=dict(os.environ, PATH=temp + os.pathsep + os.environ["PATH"],
                             GITHUB_REPOSITORY=repo, AFTER=after, ROWS="\n".join(json.dumps(p) for page in pages for p in page),
                             PR=json.dumps(pr))).returncode

            for pages, pr in [
                ([], detail), ([[summary, summary]], detail), ([[{}]], detail),
                ([[summary]], dict(detail, merged=False)),
                ([[summary]], dict(detail, merge_commit_sha=intermediate)),
                ([[summary]], dict(detail, base=dict(base, ref="next"))),
                ([[summary]], dict(detail, commits=1)),  # Previous independent integration in push.
                ([[summary]], dict(detail, commits=3)),  # Only a suffix of this PR.
            ]:
                self.assertNotEqual(invoke(pages, pr), 0)
                self.assertFalse(self.git("ls-remote", "--tags", "origin"))
            self.assertEqual(invoke([[summary]], detail), 0)
            self.assertEqual(self.git("ls-remote", "origin", "refs/tags/v0.1.1").split()[0], after)

"""Exercise the public CLI using a controlling PTY and disposable fixture only."""
import errno
import json
import os
from pathlib import Path
import pty
import select
import subprocess
import sys
import tempfile

binary, vault, source, source_note, asset = sys.argv[1:]
root = Path(vault)
command = [binary, "--vault", vault, "pm", "review"]
claim = root / "01_Sources/Evidence/EVD-ONE.md"
extract = root / f"01_Sources/Extracted/{source}.md"
extract.parent.mkdir(exist_ok=True)
extract.write_text("Synthetic extraction of page one.")
proposal = dict(target_id="EVD-ONE", id="REVIEW-CLAIM", title="Classroom review",
                body="# Classroom review\n\nInspected synthetic line.", coverage="full",
                locator="text line 1", review_scope="One line", review_method="Read original and claim",
                review_basis="original_and_extraction", suggested_outcome="verified",
                findings="Text matches the synthetic classroom booking")


def snapshot():
    return {str(p.relative_to(root)): p.read_bytes() for p in root.rglob("*") if p.is_file()}


def run(*args, success=True, data=None):
    p = subprocess.run(command + list(args), input=data or b"", capture_output=True, timeout=30)
    assert (p.returncode == 0) == success, (args, p.stderr)
    return p.stdout


def preview():
    return json.loads(run("preview", "--proposal", str(path), "--json"))["proposal_sha256"]


def terminal(digest, at_confirm=None, confirm=b"RECORD", outcome=b"verified", success=True):
    pid, fd = pty.fork()
    if not pid:
        os.execv(binary, command + ["record", "--proposal", str(path), "--expect", digest])
    transcript = b""
    prompts = [(b"Actual reviewer:", b"Fixture operator"),
               (b"Actual review time", terminal_time),
               (b"Your observed outcome", outcome),
               (b"Type RECORD to save:", confirm)]
    try:
        while True:
            assert select.select([fd], [], [], 30)[0], transcript
            try:
                block = os.read(fd, 65536)
            except OSError as e:
                if e.errno == errno.EIO:
                    break
                raise
            if not block:
                break
            transcript += block
            if prompts and prompts[0][0] in transcript:
                prompt, reply = prompts.pop(0)
                if prompt.startswith(b"Type RECORD") and at_confirm:
                    at_confirm()
                os.write(fd, reply + b"\n")
    finally:
        os.close(fd)
        _, status = os.waitpid(pid, 0)
    assert (os.waitstatus_to_exitcode(status) == 0) == success, transcript
    return transcript


terminal_time = b"2026-02-01T00:00:00Z"

with tempfile.TemporaryDirectory() as folder:
    path = Path(folder) / "proposal.json"
    def write():
        path.write_text(json.dumps(proposal))
    write()
    before = snapshot()
    digest = preview()
    assert digest.encode() in run("preview", "--proposal", "-",
                                  data=path.read_bytes())
    assert before == snapshot()
    run("record", "--proposal", str(path), "--expect", digest, success=False)
    terminal("0"*64, success=False)
    terminal(digest, confirm=b"cancel", success=False)
    assert before == snapshot()
    proposal.update(id="EVD-ONE")
    write()
    run("preview", "--proposal", str(path), success=False)
    assert snapshot() == before
    proposal.update(target_id=source, id="REVIEW-PART", coverage="partial",
                    follow_up="Inspect remaining lines", review_basis="original")
    write()
    terminal(preview(), outcome=b"follow_up")
    partial = (root/"01_Sources/Reviews/REVIEW-PART.md").read_text()
    assert 'outcome: "follow_up"' in partial
    def validation():
        p = subprocess.run([binary,"--vault",vault,"pm","validate"],capture_output=True)
        return p.stdout
    assert b"SOURCE_REVIEW" in validation()
    proposal.update(id="REVIEW-SOURCE", coverage="full",
                    previous_records=["[[01_Sources/Reviews/REVIEW-PART]]"])
    write()
    # Corrections must follow the previous recorded event.
    # Supply a later operator time for the next two submissions.
    terminal_time = b"2026-02-02T00:00:00Z"
    terminal(preview())
    assert b"SOURCE_REVIEW" not in validation()
    assert any(code in validation() for code in (b"EVIDENCE_REVIEW", b"VISUAL_REVIEW_REQUIRED"))
    proposal.update(id="REVIEW-CLAIM",target_id="EVD-ONE", previous_records=[],
                    review_basis="original_and_extraction")
    write()
    before = snapshot()
    digest = preview()
    assert b"Type RECORD" in terminal(digest, confirm=b"cancel", success=False)
    assert snapshot() == before
    for changed in (path, root / asset, claim, root / source_note, extract, root/"01_Sources/Reviews/REVIEW-SOURCE.md"):
        original = changed.read_bytes()
        def mutate():
            changed.write_bytes(original + b"\n")
        mutate()
        terminal(digest, success=False)
        changed.write_bytes(original)
        transcript = terminal(digest, mutate, success=False)
        assert b"Type RECORD" in transcript, transcript
        changed.write_bytes(original)
        assert snapshot() == before
    terminal(preview())
    assert b"EVIDENCE_REVIEW" not in validation()
    run("preview", "--proposal", str(path), success=False)
    assert len(list((root/"90_Agent/Runs").glob("EDIT-*.md"))) == 3

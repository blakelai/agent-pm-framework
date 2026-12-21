"""Exercise the human validation display with real CLI input and output terminals."""
import errno
import hashlib
import json
import os
from pathlib import Path
import pty
import subprocess
import sys

binary, root = sys.argv[1], Path(sys.argv[2])
repo = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(repo / "tests/legacy"))
from pmkit.vault import read_note, save_note

def edit(path, **changes):
    meta, body = read_note(root / path)
    save_note(root / path, dict(meta, **changes), body)

def command(*args):
    return [binary, "--vault", str(root), *args]

def display(*flags, expected=0):
    master, slave = pty.openpty()
    try:
        with subprocess.Popen(command("pm", "validate", *flags), stdout=slave) as process:
            os.close(slave)
            data = bytearray()
            while True:
                try:
                    part = os.read(master, 8192)
                except OSError as exc:
                    if exc.errno != errno.EIO:
                        raise
                    break
                if not part:
                    break
                data.extend(part)
            assert process.wait() == expected, data
    finally:
        os.close(master)
    return data.decode()

def raw():
    return json.loads(subprocess.check_output(command("pm", "validate", "--json")))

drafts = [f["file"] for f in raw()["findings"] if f["code"] == "DRAFT"]
for path in drafts:
    edit(path, owner=None, sprint=None)
brd = "04_Requirements/BRD/BRD-001.md"
meta, body = read_note(root / brd)
save_note(root / "04_Requirements/BRD/BRD-002.md", dict(meta, id="BRD-002"), body)
edit("00_Governance/Settings.md", clarification_mode="delivery-focused")
q = "07_Decisions/QUESTION-001.md"
targets = ["04_Requirements/Items/REQ-001.md", "05_Backlog/PBI-001.md"]
edit(q, session_id="fixture", clarification_schema="clarification-v1",
     blocking_scope="records", affected_ids=[], affected_paths=targets)
assert "Execution remains pending" not in display()
evidence = b"Known design; test accounts are needed to run the checks."
src = "01_Sources/Assets/" + hashlib.sha256(evidence).hexdigest() + ".md"
(root / src).write_bytes(evidence)
for target in targets:
    args = command("questions", "execution-scope", q, "--target", target, "--evidence", src)
    digest = json.loads(subprocess.check_output(args))["review_sha256"]
    subprocess.run([sys.executable, str(Path(__file__).with_name("execution_scope_pty.py")),
                    *args, "--expect", digest], check=True)
receipts = root / ".pm-agent/execution-scope/v1"
before = {p.name: p.read_bytes() for p in receipts.iterdir()}
result = raw()
assert (result["errors"], result["warnings"], len(result["findings"])) == (0, 20, 20), result["findings"]
strict = subprocess.run(command("pm", "validate", "--json", "--strict"), capture_output=True)
assert strict.returncode == 1 and json.loads(strict.stdout)["findings"] == result["findings"]
report = display("--strict", expected=1)
assert "0 errors · 9 provisional documents · 2 follow-ups" in report, report
assert "WARN DRAFT" not in report and "warnings: 20" not in report
assert "Review this evidence before approval" in report
assert "Execution remains pending" in report and all(p in report for p in targets)
assert "Execution remains pending" not in result["reports"][0]["content"]
assert before == {p.name: p.read_bytes() for p in receipts.iterdir()}
(root / src).write_bytes(b"Changed source")
stale = display()
assert "FOLLOWUP_OWNER" in stale and "Execution remains pending" not in stale
(root / src).write_bytes(evidence)
damaged = next(receipts.iterdir())
lost = json.loads(damaged.read_bytes())["scope"]["target"]
damaged.write_bytes(b"invalid")
unavailable = display()
assert "FOLLOWUP_OWNER" in unavailable and "Execution remains pending" in unavailable
annotation = next(line for line in unavailable.splitlines() if "Execution remains pending" in line)
assert lost not in annotation and all(target in annotation for target in targets if target != lost)
edit(brd, doc_status="in_review")
assert "ERROR OWNERSHIP" in display(expected=1)

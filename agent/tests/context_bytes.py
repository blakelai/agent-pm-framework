"""Run from a full clone with cached Cargo dependencies and Python 3.12+.

python3 agent/tests/context_bytes.py > comparison.csv

Only temporary git archives are instrumented. Fixed loopback fixtures report
UTF-8 JSON body bytes, excluding HTTP headers. No live provider or usage data.
"""
import csv
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[2]
BASE = "e3b89043459aa6ae9c6a5e399711c2640d90fbbe"
CASES = {
    "repair": "decision_draft_greenfield_create_after_revision",
    "brownfield_adoption": "workflow_resume_after_brownfield_adoption",
    "ordinary_brd_revisions": "workflow_resume_after_ordinary_brd_revisions",
    "two_decisions_on_one_brd": "workflow_resume_after_two_decisions_on_one_brd",
    "large": "workflow_window_large_read",
}
FIELDS = "stable goal step live archive tools frame total".split()


def insert(path, anchor, code):
    text = path.read_text()
    if text.count(anchor) != 1:
        raise ValueError(f"Update probe for {path.name}")
    path.write_text(text.replace(anchor, code + anchor))


def instrument(agent):
    insert(agent / "src/runtime/step_context.rs", "        runtime\n            .provider\n            .complete(", r"""
        use std::io::Write;
        let bytes = |s: &str| serde_json::to_vec(s).unwrap().len() - 2;
        let archived = self.task.split_once("Completed BRD exchanges").map_or(0, |(_, tail)| {
            bytes("Completed BRD exchanges") + bytes(tail.split_once("Current BRD versions").unwrap().0)
        });
        let mut file = std::fs::OpenOptions::new().append(true).open(std::env::var("COUNTS")?)?;
        writeln!(file, "layers {} {} {} {}", bytes(&g.core)+bytes(&g.catalog),
            bytes(&self.task)-archived, bytes(&self.step.methods)+bytes(&self.step.evidence), archived)?;
""")
    insert(agent / "src/provider.rs", "        let _ = events.send(Event::Usage(None));", r"""
        use std::io::Write;
        let (protocol, system, rows) = if let Some(messages) = body["messages"].as_array() {
            ("C", &messages[0]["content"], &messages[1..])
        } else {
            ("R", &body["instructions"], body["input"].as_array().unwrap().as_slice())
        };
        let mut live = 0;
        let mut archive = 0;
        for item in rows {
            if item["content"].as_str().is_some_and(|s| s.starts_with("[Application context checkpoint")) {
                archive += item.to_string().len();
            } else {
                live += item.to_string().len();
            }
        }
        let schemas = body["tools"].to_string();
        let role = if schemas.contains("submit_grounding_review") {"review"} else {"author"};
        let mut file = std::fs::OpenOptions::new().append(true).open(std::env::var("COUNTS")?)?;
        writeln!(file, "{protocol} {role} {} {live} {archive} {} {}", system.to_string().len()-2,
            schemas.len(), serde_json::to_vec(&body)?.len())?;
""")


def baseline_variant(base, candidate):
    # Copy just the stress fixture into the baseline, without candidate assertions.
    source = (candidate / "tests/integration.rs").read_text()
    start = source.index("#[tokio::test]\nasync fn workflow_window_large_read()")
    test = source[start:source.index("#[tokio::test]", start + 1)]
    start = source.index("    let n = if matches!(case, WorkflowCase::Large")
    anchor = "    let mut selection = revise;"
    read = source[start:source.index(anchor, start)]
    path = base / "tests/integration.rs"
    insert(path, "enum WorkflowCase {", test)
    insert(path, "    Ordinary,\n    Design,", "    Large,\n")
    insert(path, anchor, read.replace(" | WorkflowCase::Recent", ""))


def replay(agent, tmp):
    instrument(agent)
    counts = tmp / "counts"
    env = dict(os.environ, COUNTS=str(counts), CARGO_TARGET_DIR=str(tmp / "target"),
               PM_AGENT_GLOBAL_CONFIG=str(tmp / "approvals.toml"), CARGO_PROFILE_TEST_DEBUG="0")
    for label, test in CASES.items():
        counts.write_text("")
        subprocess.run(["cargo", "test", "--locked", "--offline", "--test", "integration",
                        test, "--", "--exact"], cwd=agent, check=True, env=env, stdout=sys.stderr)
        number = {"C": 0, "R": 0}
        layers = None
        for line in counts.read_text().splitlines():
            if line.startswith("layers "):
                assert layers is None
                layers = list(map(int, line.split()[1:]))
                continue
            protocol, role, *values = line.split()
            system, live, archive, tools, total = map(int, values)
            # Reviewers have their own independent step instructions.
            assert (layers is None) == (role == "review")
            stable, goal, step, extra = layers or (0, 0, system, 0)
            assert system == stable + goal + step + extra
            layers = None
            frame = total - system - live - archive - tools
            assert frame > 0
            number[protocol] += 1
            yield (label, protocol, number[protocol], role), (stable, goal, step, live,
                                                            archive + extra, tools, frame, total)
        assert all(number.values()) and layers is None


def main(tmp):
    for name, revision in [("base", BASE), ("candidate", sys.argv[1] if len(sys.argv) > 1 else "HEAD")]:
        path = tmp / "source.tar"
        subprocess.run(["git", "archive", "-o", path, revision], cwd=ROOT, check=True)
        with tarfile.open(path) as archive:
            archive.extractall(tmp / name, filter="data")
    base, candidate = tmp / "base/agent", tmp / "candidate/agent"
    baseline_variant(base, candidate)
    rows = list(replay(base, tmp))
    output = csv.writer(sys.stdout, lineterminator="\n")
    output.writerow(["fixture", "protocol", "request", "role", *FIELDS, *(f+"2" for f in FIELDS)])
    for (key, before), (other, after) in zip(rows, replay(candidate, tmp), strict=True):
        assert key == other
        output.writerow([*key, *before, *after])


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        main(Path(directory))

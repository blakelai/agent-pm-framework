"""Compare complete outbound requests in temporary git archives (Python 3.12+).

Run from a full clone with cached Cargo dependencies. Only the named synthetic
loopback tests execute. No request or diagnostic is stored outside the scratch
directory. The regular Rust suite also pins the two-turn language/mode matrix.
"""
import io
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[2]
BASE = "3ea79eb6e55fdcee7be075161213dd85cc254a49"
PROBE = "binary_probe_and_last_do_not_create_sessions_or_launch_configured_mcp"
CASES = (
    PROBE,
    "mcp_without_allowlist_still_requires_an_exact_call_decision",
    "chat_cli_reopens_and_applies_only_the_named_draft_preview",
    "decision_draft_responses_create",
    "response_language_is_in_both_system_prompts_and_pinned_on_resume",
    "grounding_repair_reopens_only_with_the_exact_completed_response",
    "strict_responses_repair_replay_after_opt_out",
    "responses_protocol_executes_the_same_grounding_gate",
    "decision_draft_create_continue_without_held_question",
    "decision_draft_token_limit_preserves_revision_and_repair",
    "context_compaction_replays_long_sessions_in_both_protocols_and_preserves_history",
    "delegated_research_publishes_before_parent_resumes_and_fresh_cli_reuses_it",
    "scoped_question_allows_explicit_independent_work_but_blocks_other_sessions",
    "focused_public_chat_only_asks_requested_management_work",
)


def instrument(src):
    # Stabilize inputs before constructing documents, pins, and hashes.
    # Share an ID sequence across the test and its child CLI processes.
    for name in ("probe.rs", "runtime.rs", "clarification.rs", "records.rs",
                 "draft_preview.rs", "runtime/step_context.rs"):
        path = src / name
        text = path.read_text().replace("uuid::Uuid::new_v4()", "crate::fixed_fixture_uuid()")
        clock = "chrono::DateTime::<{}>::from_timestamp(1798000000, 0).unwrap()"
        text = text.replace("chrono::Utc::now()", clock.format("chrono::Utc"))
        path.write_text(text.replace("Utc::now()", clock.format("Utc")))
    # Read receipts hash the absolute Vault root. The evidence command also
    # returns that path. Use the same disposable location before either runs.
    fixture = src.parent / "tests/support/session_contract.rs"
    text = fixture.read_text()
    anchor = "let dir = tempfile::tempdir().unwrap();"
    if text.count(anchor) != 1:
        raise ValueError("Update the synthetic Vault creation point")
    fixture.write_text(text.replace(anchor, """
    let capture = std::path::PathBuf::from(std::env::var_os("PROMPT_CAPTURE").unwrap());
    let dir = tempfile::Builder::new().prefix("vault").rand_bytes(0)
        .tempdir_in(capture.parent().unwrap()).unwrap();
    """))
    with (src / "lib.rs").open("a") as lib:
        lib.write("""
pub fn fixed_fixture_uuid() -> uuid::Uuid {
    use std::io::Write;
    let mut path = std::path::PathBuf::from(std::env::var("PROMPT_CAPTURE").unwrap());
    path.set_extension("ids");
    let mut file = std::fs::OpenOptions::new().append(true).create(true).open(path).unwrap();
    file.lock().unwrap();
    file.write_all(b".").unwrap();
    uuid::Uuid::from_u128(0x40008000000000000000 + file.metadata().unwrap().len() as u128)
}
""")
    provider = src / "provider.rs"
    anchor = '        t.finish = "connection".into();'
    text = provider.read_text()
    if text.count(anchor) != 1:
        raise ValueError("Update the send_observed capture point")
    provider.write_text(text.replace(anchor, """
        use std::io::Write;
        let path = std::env::var("PROMPT_CAPTURE").unwrap();
        let mut file = std::fs::OpenOptions::new().append(true).create(true).open(path).unwrap();
        writeln!(file, "{}", json!([t.context_sha256, body])).unwrap();
""" + anchor))


def capture(scratch, label, revision):
    root = scratch / label
    data = subprocess.check_output(["git", "archive", revision], cwd=ROOT)
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        archive.extractall(root, filter="data")
    instrument(root / "agent/src")
    for case in CASES:
        path = scratch / f"{label}-{case}"
        env = dict(os.environ, CARGO_TARGET_DIR=str(scratch / "target"),
                   PROMPT_CAPTURE=str(path), CARGO_INCREMENTAL="0", CARGO_PROFILE_DEV_DEBUG="0")
        subprocess.run(["cargo", "test", "--offline", "--locked", "--test",
                        "probe" if case == PROBE else "integration",
                        case, "--", "--exact"], cwd=root / "agent", env=env, check=True)
        rows = path.read_bytes().splitlines()
        if not rows:
            raise ValueError(f"No requests in {case}")
        yield rows


def main(candidate):
    with tempfile.TemporaryDirectory() as tmp:
        scratch = Path(tmp)
        baseline = list(capture(scratch, "base", BASE))
        total = 0
        for case, before, after in zip(CASES, baseline, capture(scratch, "candidate", candidate), strict=True):
            if len(before) != len(after):
                raise ValueError(f"{case} request count changed from {len(before)} to {len(after)}")
            for index, (left, right) in enumerate(zip(before, after), 1):
                if left != right:
                    raise ValueError(f"{case} request or context hash changed at dispatch {index}")
            total += len(before)
        print(f"{total} complete requests matched across {len(CASES)} fixtures")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "HEAD")

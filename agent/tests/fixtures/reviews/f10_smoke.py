"""Optional native F10 smoke. Run with python3, pexpect, pyte and a built pm-agent."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import pexpect
import pyte

binary = str(Path(sys.argv[1]).resolve())
with tempfile.TemporaryDirectory(prefix="material-f10-") as tmp:
    root = Path(tmp)
    vault = root / "classroom"
    args = ["--vault", str(vault), "--config", str(root/"offline.toml")]
    def cli(*cmd):
        subprocess.run([binary, *args, *cmd], check=True, stdout=subprocess.DEVNULL)
    cli("vault", "init")
    (vault/"brief.txt").write_text("Classroom A has twelve chairs.")
    cli("pm", "ingest", "brief.txt")
    source = next((vault/"01_Sources/Notes").glob("SRC-*.md")).stem
    cli("pm", "evidence", "--id", "EVD-CHAIRS", "--source", source,
        "--locator", "line 1", "--claim", "Twelve chairs.")
    asset = next(p for p in (vault/"01_Sources/Assets").rglob("*") if p.is_file())
    reviews = vault/"01_Sources/Reviews"
    def notes():
        return sorted(reviews.glob("REVIEW-*.md"))
    child = pexpect.spawn(binary, [*args, "tui"], encoding="utf-8",
                          env={**os.environ, "TERM": "xterm-256color"}, dimensions=(28, 55))
    child.delaybeforesend = 0.02
    screen = pyte.Screen(55, 28)
    stream = pyte.Stream(screen)
    def pump():
        try:
            while True:
                stream.feed(child.read_nonblocking(65536, .05))
        except pexpect.TIMEOUT:
            pass
    def key(seq):
        child.send(seq)
        time.sleep(.06)
        pump()
    def see(fragment):
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            pump()
            if fragment in "\n".join(screen.display):
                return
        raise AssertionError(fragment + "\n" + "\n".join(screen.display))
    def wait_for(predicate):
        deadline = time.monotonic() + 5
        while not predicate() and time.monotonic() < deadline:
            pump()
        assert predicate(), "\n".join(screen.display)
    def point(label):
        for y, line in enumerate(screen.display):
            if label in line:
                return (line.index(label) + 1, y + 1)
        raise AssertionError(label + "\n" + "\n".join(screen.display))
    def click(pos):
        x, y = pos
        key(f"\033[<0;{x};{y}M\033[<0;{x};{y}m")
    down = "\033[B"
    def fill(value):
        key("\r")
        key("\x03")
        key("\033[200~" + value + "\033[201~")
        key("\t")
    def inspect_material():
        see("Materials · ")
        key("r")
        see("Checked ")
    def after_save():
        # Save refreshes Materials immediately; the knowledge monitor then
        # observes the changed note and invalidates any open preview.
        see("Materials · ")
        see("Metadata refreshed; Enter or R rechecks current files.")
    def open_form(tab):
        inspect_material()
        key(tab)
        key("v")
        see("Where · Coverage")
    try:
        see("Ready — browsing is local")
        key("\033[21~")
        open_form("1")
        fill("partial")
        for value in ["line 1", "First line", "Compared text", "original",
                      "The literal *not emphasis* matched.", "follow_up",
                      "Inspect remaining material", "Fixture operator", "2026-01-01T01:00:00Z"]:
            key(down)
            fill(value)
        for label, prompt in [("^R Record", "Record review?"), ("^S Draft", "Save draft?")]:
            location = point(label)
            click(location)
            see(prompt)
            click(location)
            see(prompt)
            assert not notes(), "Second mouse-down saved a material review"
        see("Save draft?")
        click(point("Confirm draft"))
        wait_for(lambda: len(notes()) == 1)
        draft = notes()[0]
        assert 'workflow_status: "draft"' in draft.read_text()
        assert "    The literal *not emphasis* matched." in draft.read_text()
        # Simulate a pre-existing manual body and verify reopening preserves it.
        after_save()
        inspect_material()
        head = draft.read_text().split("\n---\n", 1)[0]
        draft.write_text(head+"\n---\n\n# Original manual body\n\nClassroom.\n")
        # Await the observed invalidation of the checked report for this edit.
        see("Metadata refreshed; Enter or R rechecks current files.")
        inspect_material()
        key("4")
        key("e")
        see("Where · Coverage")
        key("a")
        see("Advanced · Title")
        key("\x12")
        see("Record review?")
        key("\r")
        wait_for(lambda: 'workflow_status: "recorded"' in draft.read_text())
        assert "# Original manual body" in draft.read_text()
        after_save()
        open_form("1")
        key("c")
        see("Previous review links")
        fill("[[01_Sources/Reviews/"+draft.stem+"]]")
        key("\x04")
        key("y")
        assert len(notes()) == 1
        open_form("1")
        fill("full")
        for value in ["all lines", "Entire source", "Compared text", "original",
                      "Complete fixture matched.", "verified", "Fixture operator", "2026-01-02T01:00:00Z"]:
            key(down)
            fill(value)
        # The list is scrolled on this narrow terminal. Commit the active
        # outcome via mouse-down on a row below the conditional Follow-up.
        for choice, clicked, expected in [
            ("follow_up", "Who · Reviewer", "Fixture operator"),
            ("verified", "When · Actual time", "2026-01-02T01:00:00Z"),
        ]:
            if clicked == "When · Actual time":
                key(down)  # Bring Actual time into the scrolled viewport.
            click(point("Result · Outcome"))
            key("\x03")
            key("\033[200~" + choice + "\033[201~")
            click(point(clicked))
            # Selected field help is separate from the list row.
            see(clicked + " — ")
            assert expected in "\n".join(screen.display)
            key("\t")
        key("c")
        fill("[[01_Sources/Reviews/"+draft.stem+"]]")
        key("\x12")
        see("Record review?")
        key("\r")
        wait_for(lambda: len(notes()) == 2)
        successor = next(p for p in notes() if p != draft).read_text()
        assert 'coverage: "full"' in successor and draft.stem in successor
        after_save()
        open_form("3")
        key(down)
        see("Locator (fixed)")
        key("\r")
        see("Locator pinned")
        key("\x13")
        see("Save draft?")
        original = asset.read_bytes()
        asset.write_bytes(original+b" changed")
        key("\r")
        see("Original hash mismatch")
        assert len(notes()) == 2
        print("F10 narrow terminal: repeated clicks, deliberate mouse/Enter confirmation, conditional row insertion/removal, draft, recorded partial, literal findings, legacy manual body, correction cancel, fixed claim locator, stale refusal passed")
    finally:
        child.close(force=True)

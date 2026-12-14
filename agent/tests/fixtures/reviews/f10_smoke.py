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
        for _ in range(30):
            pump()
            if fragment in "\n".join(screen.display):
                return
        raise AssertionError(fragment + "\n" + "\n".join(screen.display))
    down = "\033[B"
    def fill(value):
        key("\r")
        key("\x03")
        key("\033[200~" + value + "\033[201~")
        key("\t")
    def open_form(tab):
        for _ in range(8):
            key("r")
            time.sleep(.35)
            key(tab)
            key("v")
            if "Where · Coverage" in "\n".join(screen.display):
                return
        see("Where · Coverage")
    try:
        time.sleep(.6)
        key("\033[21~")
        open_form("1")
        fill("partial")
        for value in ["line 1", "First line", "Compared text", "original",
                      "The literal *not emphasis* matched.", "follow_up",
                      "Inspect remaining material", "Fixture operator", "2026-01-01T01:00:00Z"]:
            key(down)
            fill(value)
        key("\x12")
        see("Ctrl+R confirms")
        assert not notes()
        key("\x13")
        see("Ctrl+S confirms")
        key("\x13")
        assert len(notes()) == 1, "\n".join(screen.display)
        draft = notes()[0]
        assert 'workflow_status: "draft"' in draft.read_text()
        assert "    The literal *not emphasis* matched." in draft.read_text()
        # Simulate a pre-existing manual body and verify reopening preserves it.
        head = draft.read_text().split("\n---\n", 1)[0]
        draft.write_text(head+"\n---\n\n# Original manual body\n\nClassroom.\n")
        key("r")
        time.sleep(.35)
        key("4")
        key("e")
        see("Where · Coverage")
        key("a")
        see("Advanced · Title")
        key("\x12")
        see("Ctrl+R confirms")
        key("\x12")
        assert 'workflow_status: "recorded"' in draft.read_text()
        assert "# Original manual body" in draft.read_text()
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
        key("c")
        fill("[[01_Sources/Reviews/"+draft.stem+"]]")
        key("\x12")
        see("Ctrl+R confirms")
        key("\x12")
        assert len(notes()) == 2, "\n".join(screen.display)
        successor = next(p for p in notes() if p != draft).read_text()
        assert 'coverage: "full"' in successor and draft.stem in successor
        open_form("3")
        key(down)
        see("Locator (fixed)")
        key("\r")
        see("Locator pinned")
        key("\x13")
        see("Ctrl+S confirms")
        original = asset.read_bytes()
        asset.write_bytes(original+b" changed")
        key("\x13")
        see("Original hash mismatch")
        assert len(notes()) == 2
        print("F10 narrow terminal: draft, recorded partial, literal findings, legacy manual body, correction cancel, fixed claim locator, stale refusal passed")
    finally:
        child.close(force=True)

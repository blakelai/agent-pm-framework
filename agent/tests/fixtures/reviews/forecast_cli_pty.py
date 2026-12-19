"""Verify operator-terminal forecast review using only the caller's disposable Vault."""
import errno
import json
import os
from pathlib import Path
import pty
import re
import select
import subprocess
import sys

binary, vault, file = sys.argv[1:]
sheet = Path(file)
cmd = [binary, "--vault", vault, "forecast-input", "--file", file]
review = cmd + ["--review"]
preview = json.loads(subprocess.check_output(cmd))
receipt = Path(vault, ".pm-agent/forecast-inputs/terminal-v1",
               preview["fingerprint"] + ".json")
assert not receipt.exists()
assert subprocess.run(review, input=b"CONFIRM\n", capture_output=True).returncode
assert subprocess.run(cmd + ["--confirm", preview["fingerprint"]],
                      input=b"yes\n", capture_output=True).returncode
assert not receipt.exists()

def terminal(mode, changed=None):
    pid, fd = pty.fork()
    if not pid:
        if mode == "redirected":
            os.dup2(os.open(os.devnull, os.O_RDONLY), 0)
        os.execv(binary, review)
    output = bytearray()
    responded = False
    before = changed.read_bytes() if changed else None
    try:
        while True:
            assert select.select([fd], [], [], 30)[0], bytes(output)
            try:
                chunk = os.read(fd, 65536)
            except OSError as exc:
                if exc.errno == errno.EIO:
                    break
                raise
            if not chunk:
                break
            output.extend(chunk)
            match = re.search(rb"Type (CONFIRM [a-f0-9]{32}) to record .*?cancel:", output)
            if match and not responded:
                shown = output[:match.start()].decode().replace("\r\n", "\n")
                for q in preview["questions"]:
                    assert all(q[k].strip() in shown for k in ("path", "title", "body")), shown
                assert preview["original"].strip() in shown and preview["preview"] in shown
                assert not receipt.exists()
                if changed:
                    changed.write_bytes(before + b"\n")
                os.write(fd, (b"" if mode == "cancel" else match.group(1)) + b"\n")
                responded = True
    finally:
        os.close(fd)
        _, status = os.waitpid(pid, 0)
        if changed:
            changed.write_bytes(before)
    assert responded == (mode != "redirected")
    assert (os.waitstatus_to_exitcode(status) == 0) == (mode == "accept"), bytes(output)
    assert receipt.exists() == (mode == "accept")

terminal("redirected")
terminal("cancel")
terminal("stale", sheet)
terminal("stale", Path(vault, preview["operator_input"]["source"]))
terminal("stale", Path(vault, preview["questions"][0]["path"]))
terminal("accept")
assert receipt.read_bytes() == sheet.read_bytes()

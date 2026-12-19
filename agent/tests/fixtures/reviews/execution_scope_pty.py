"""Confirm an execution-only scope in the fixture's controlling terminal."""
import errno
import os
import pty
import re
import select
import sys

pid, fd = pty.fork()
if pid == 0:
    os.execv(sys.argv[1], sys.argv[1:])
output = bytearray()
confirmed = False
try:
    while True:
        assert select.select([fd], [], [], 15)[0], output
        try:
            chunk = os.read(fd, 65536)
        except OSError as exc:
            if exc.errno == errno.EIO:
                break
            raise
        if not chunk:
            break
        output.extend(chunk)
        match = re.search(rb"Type (CLASSIFY [0-9a-f]{32}) to confirm", output)
        if match and not confirmed:
            assert b"behavior_evidence" in output and b"question_note" in output
            os.write(fd, match.group(1) + b"\n")
            confirmed = True
finally:
    os.close(fd)
    _, status = os.waitpid(pid, 0)
assert confirmed and os.waitstatus_to_exitcode(status) == 0, output

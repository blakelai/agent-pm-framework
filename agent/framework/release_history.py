"""Capture or verify offline managed baselines against the target main commit."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tomllib

HISTORY = Path("agent/framework/history")
MANIFEST = "agent/Cargo.toml"
INVENTORY = "agent/framework/starter.tsv"
LIMIT = 10


def git(*args):
    return subprocess.check_output(["git", *args])


def version_tuple(value):
    if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", value):
        raise ValueError(f"Use a stable major.minor.patch release version: {value}")
    return tuple(map(int, value.split(".")))


def digest(data):
    return hashlib.sha256(data).hexdigest()


def managed_files(read):
    managed = {}
    for row in read(INVENTORY).decode().splitlines():
        if row.startswith("managed\t"):
            _, path = row.split("\t")
            if not re.fullmatch(r"[A-Za-z0-9._/-]+", path) or any(
                part in ("", ".", "..") for part in path.split("/")
            ) or path in managed:
                raise ValueError(f"Invalid managed inventory path: {path}")
            managed[path] = read(path)
    if not managed:
        raise ValueError("Empty managed inventory")
    return managed


def expected_files(base, current, current_version):
    def at(revision, path):
        mode = git("ls-tree", revision, "--", path).split(maxsplit=1)[:1]
        if mode not in ([b"100644"], [b"100755"]):
            raise ValueError(f"Expected a regular tracked file at {revision}:{path}")
        return git("show", f"{revision}:{path}")

    base = git("rev-parse", "--verify", f"{base}^{{commit}}").decode().strip()
    subprocess.run(["git", "merge-base", "--is-ancestor", base, "HEAD"], check=True)
    index_path = (HISTORY / "index.json").as_posix()
    prior = []
    if git("ls-tree", base, "--", index_path):
        prior = json.loads(at(base, index_path))
    revisions = [entry["revision"] for entry in prior[-(LIMIT - 1):]] + [base]
    current_hashes = {digest(data) for data in current.values()}
    output = {}
    entries = []
    last_version = None
    for revision in revisions:
        if not re.fullmatch(r"[0-9a-f]{40}", revision):
            raise ValueError("Invalid history revision")
        version = tomllib.loads(at(revision, MANIFEST).decode())["package"]["version"]
        numeric = version_tuple(version)
        if last_version is not None and numeric <= last_version:
            raise ValueError("Baseline versions must increase")
        last_version = numeric
        files = managed_files(lambda path: at(revision, path))
        hashes = {path: digest(data) for path, data in sorted(files.items())}
        for path, sha in hashes.items():
            if sha not in current_hashes:
                output[f"blobs/{sha}"] = files[path]
        content = digest(json.dumps(hashes, separators=(",", ":")).encode())
        entries.append(dict(revision=revision, release=dict(
            format=2, version=version, content_sha256=content, managed=hashes
        )))
    if version_tuple(current_version) <= last_version:
        raise ValueError(f"Cargo version {current_version} must advance beyond target {version}")
    output["index.json"] = (json.dumps(entries, indent=2) + "\n").encode()
    return output


def run(base, capture):
    version = tomllib.loads(Path(MANIFEST).read_text())["package"]["version"]
    packages = tomllib.loads(Path("agent/Cargo.lock").read_text())["package"]
    if [p["version"] for p in packages if p["name"] == "pm-agent"] != [version]:
        raise ValueError("Update the pm-agent Cargo.lock entry to the Cargo package version")
    expected = expected_files(base, managed_files(lambda p: Path(p).read_bytes()), version)
    if HISTORY.is_symlink() or any(p.is_symlink() for p in HISTORY.rglob("*")):
        raise ValueError("Unexpected symlink in release history")
    existing = {p.relative_to(HISTORY).as_posix(): p for p in HISTORY.rglob("*") if p.is_file()}
    if capture:
        for name, data in expected.items():
            target = HISTORY / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
        for name in existing.keys() - expected.keys():
            if not re.fullmatch(r"blobs/[0-9a-f]{64}", name):
                raise ValueError(f"Unexpected history file: {name}")
            existing[name].unlink()
    elif existing.keys() != expected.keys() or any(
        existing[name].read_bytes() != data for name, data in expected.items()
    ):
        raise ValueError("History differs from target main; rerun capture and review the diff")
    return version


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["capture", "verify"])
    parser.add_argument("--base", required=True, help="Fetched target main commit")
    args = parser.parse_args()
    run(args.base, args.action == "capture")

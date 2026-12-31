"""Offline operator setup. Only share the selected case and its clean Vault."""

from pathlib import Path
import hashlib
import check_greenfield
import json
import os
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify(folder):
    assert not any(p.is_symlink() for p in folder.rglob("*"))
    return {
        str(p.relative_to(folder)): digest(p)
        for p in sorted(folder.rglob("*"))
        if p.is_file()
        and "__pycache__" not in p.parts
        and p != folder / "MANIFEST.json"
    }


def prepare(out, binary, variant):
    brown = variant.startswith("B")
    partial = variant == "B-PARTIAL-FRESH"
    project = "BOOK-PRINT" if brown else "CLASS-SIGNUP"
    out.mkdir()
    v, case = out / "vault", out / "case"
    shutil.copytree(
        ROOT / "participant" / ("brownfield" if brown else "greenfield"), case
    )
    if partial:
        shutil.copyfile(
            ROOT / "operator/B3-original.md", next((case / "Inbox").glob("B3*"))
        )
    text = (case / "START.md").read_text()
    assert text.startswith("$pm-workflow\n") and project in text
    (out / "prompt.txt").write_text(text)
    home = out / "home"
    home.mkdir()
    env = dict(
        PM_AGENT_GLOBAL_CONFIG=str(home / "empty.toml"),
        PATH=os.environ["PATH"],
        HOME=str(home),
        XDG_CONFIG_HOME=str(home),
        GIT_CONFIG_NOSYSTEM="1",
        GIT_CONFIG_GLOBAL=os.devnull,
        GIT_AUTHOR_DATE="2026-01-01T00:00:00Z",
        GIT_COMMITTER_DATE="2026-01-01T00:00:00Z",
    )
    record = dict(
        variant=variant,
        execution_kind="fixed",
        performed_by="operator",
        provider_shim="none",
        planning="not_run",
        inputs=verify(case),
        binary_sha256=digest(binary),
        manifests={
            k: digest(ROOT / k / "MANIFEST.json") for k in ["operator", "participant"]
        },
        steps=[],
    )

    def run(name, *args, vault=v):
        cmd = [binary, "--vault", vault, *args]
        proc = subprocess.run(cmd, env=env, cwd=out, capture_output=True)
        (out / (name + ".json")).write_bytes(proc.stdout)
        (out / (name + ".err")).write_bytes(proc.stderr)
        record["steps"].append(
            dict(
                command=list(map(str, cmd)), exit=proc.returncode, report=name + ".json"
            )
        )
        (out / "record.json").write_text(
            json.dumps(record, ensure_ascii=False, indent=2)
        )
        proc.check_returncode()
        data = json.loads(proc.stdout)
        assert data.get("successful", True)
        return data

    record["binary_version"] = subprocess.check_output(
        [binary, "--version"], env=env, text=True
    ).strip()
    run("init", "vault", "init")
    if brown:
        subprocess.run(
            [sys.executable, case / "bootstrap_planning.py", v]
            + (["--original"] if partial else []),
            check=True,
            env=env,
        )
        plan = run("plan", "pm", "plan")
        subprocess.run(
            [sys.executable, ROOT / "operator/check_brownfield_bootstrap.py"],
            input=json.dumps(plan).encode(),
            env=env,
            check=True,
        )
        repo = case / "repo"
        for args in [
            ["init", "-q"],
            ["add", "."],
            [
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-qm",
                "Synthetic baseline",
            ],
        ]:
            subprocess.run(["git", *args], cwd=repo, env=env, check=True)
        revision = (
            subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, env=env)
            .decode()
            .strip()
        )
        run(
            "register",
            "pm",
            "repo-add",
            "--id",
            "BOOKING",
            "--path",
            repo,
            "--wiki",
            "openwiki",
            "--code-root",
            "src",
            "--code-root",
            "tests",
        )
        snap = run("sync", "pm", "sync", "--repo", "BOOKING")["reports"][0]
        assert revision == "38a303b6d55b1881fd742526dca52769c6a065b7"
        record["repository_revision"] = revision
        assert revision in snap["content"] and "dirty: false" in snap["content"]
        assert digest(v / snap["path"]) == snap["sha256"]
    else:
        assert not (case / "repo").exists() and not list(v.rglob("SNAP-*"))
        subprocess.run(
            [sys.executable, case / "bootstrap_planning.py", v], env=env, check=True
        )
        forecast = run("plan", "pm", "plan")["forecast"]
        check_greenfield.check(forecast, case / "Inbox/G3-規劃資源.md")
    record["planning"] = "capacity_checked"
    settings = v / "00_Governance/Settings.md"
    settings.write_text(
        settings.read_text().replace(
            'clarification_mode: "full"', 'clarification_mode: "delivery-focused"'
        )
    )
    actual = run("settings", "pm", "settings", "--document-language", "zh-TW")[
        "settings"
    ]
    assert (
        actual["clarification_mode"] == "delivery-focused"
        and actual["document_language"] == "zh-TW"
    )
    charter = v / "00_Governance/Project.md"
    header = charter.read_text().split("---\n\n")[0].replace("PROJECT-NEW", project)
    header = (
        header.replace("unconfigured", "draft")
        .replace('"en"', '"zh-TW"')
        .replace("Project charter", "專案章程")
    )
    charter.write_text(
        header
        + "---\n\n"
        + text.removeprefix("$pm-workflow").split("##")[0].strip()
        + "\n"
    )
    assert f'id: "{project}"' in charter.read_text()
    record.update(charter=digest(charter), settings=actual)
    inbox = v / "01_Sources/Inbox"
    shutil.copytree(case / "Inbox", inbox, dirs_exist_ok=True)
    first = run("intake", "pm", "intake")
    count = len(list((case / "Inbox").glob("*.md")))
    assert first["imported"] == count == (3 if brown else 4)
    receipts = {r["path"]: r["source"] for r in first["files"]}
    for row in first["files"]:
        assert (
            digest(v / "01_Sources/Assets" / (row["sha256"] + ".md")) == row["sha256"]
        )
        assert (
            digest(v / row["path"]) == row["sha256"] and (v / row["source"]).is_file()
        )
    repeat = run("repeat", "pm", "intake")
    assert repeat["unchanged"] == count and not repeat["imported"]
    assert receipts == {r["path"]: r["source"] for r in repeat["files"]}
    changed = out / "update-control"
    shutil.copytree(v, changed)
    path = sorted(receipts)[0]
    with (changed / path).open("a") as stream:
        stream.write("\nSynthetic update control.\n")
    update = run("update", "pm", "intake", vault=changed)
    assert update["imported"] == 1 and update["unchanged"] == count - 1
    row = next(r for r in update["files"] if r["path"] == path)
    assert row["sha256"] == digest(changed / path) and row["source"] != receipts[path]
    assert (changed / row["source"]).is_file() and (changed / receipts[path]).is_file()
    run("validate", "pm", "validate")
    print(variant, "setup and native capacity verified")


REVISION = "6342b206db727ad2283efb82afa9529ebfac9f39"


def check(binary):
    if not __debug__:
        raise SystemExit("Enable Python assertions")
    package = binary.parent.parent
    assert (package / "REVISION").read_text().strip() == REVISION
    assert (
        digest(binary) + "  bin/pm-agent"
        in (package / "SHA256SUMS").read_text().splitlines()
    )
    for name in ("participant", "operator"):
        path = ROOT / name
        manifest = json.loads((path / "MANIFEST.json").read_text())
        assert manifest["fixture_version"] == 5 and manifest["files"] == verify(path)


if __name__ == "__main__":
    binary, output = [Path(i).resolve() for i in sys.argv[1:]]
    check(binary)
    output.mkdir()
    for variant in ("B-FULL", "B-PARTIAL-FRESH", "G"):
        prepare(output / variant, binary, variant)

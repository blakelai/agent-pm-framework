"""Apply G3 capacity defaults to a new CLASS-SIGNUP test Vault before Chat."""

import argparse
import hashlib
import os
from pathlib import Path
import tempfile

G3 = "184b43aa10a9f4799e301dec97feb7db152b3181583e94a23fcb6604b3032302"
PERIODS = [
    ("2027-03-02", "2027-03-31", 20),
    ("2027-04-01", "2027-04-30", 19),
    ("2027-05-01", "2027-05-31", 21),
    ("2027-06-01", "2027-06-28", 19),
]
SLOTS = [
    ("G3-DEV-1", "開發", "0.75"),
    ("G3-DEV-2", "開發", "0.75"),
    ("G3-QA", "測試", "0.5"),
    ("G3-ANALYSIS", "產品分析", "0.5"),
]


def table(separator, rows, note):
    before = separator + "\n\n"
    after = separator + "\n" + "".join("| " + " | ".join(row) + " |\n" for row in rows)
    return before, after + "\n" + note + "\n\n"


def apply(vault):
    source = Path(__file__).parent / "Inbox/G3-規劃資源.md"
    if hashlib.sha256(source.read_bytes()).hexdigest() != G3:
        raise ValueError("G3 has changed. Review capacity before proceeding.")
    iterations, people = [], []
    for sprint, (start, end, days) in enumerate(PERIODS, 1):
        iterations.append([str(sprint), start, end, "測試預設 " + end[:7]])
        for slot, role, fte in SLOTS:
            people.append(
                [
                    slot,
                    role,
                    str(sprint),
                    "CLASS-SIGNUP",
                    fte,
                    str(days),
                    "0",
                    "0.8",
                    "0.15",
                ]
            )
    edits = {
        "00_Governance/Project.md": ('id: "PROJECT-NEW"\n', 'id: "CLASS-SIGNUP"\n'),
        "06_Delivery/Planning.md": ("as_of: null\n", "as_of: 2027-03-01\n"),
        "06_Delivery/Iterations.md": table(
            "|---|---|---|---|",
            iterations,
            "測試預設以基準日翌日起按月規劃，六月截於兩門課試辦目標日。未承諾交付，七月起配置未定。",
        ),
        "06_Delivery/People.md": table(
            "|---|---|---|---|---:|---:|---:|---:|---:|",
            people,
            "測試預設將 G3 可用天數計入各期，六月 19 日假設皆在 6/28 前或當日，不另扣假日。代號為容量單位，無人員指派。",
        ),
    }
    pending = []
    for name, (before, after) in edits.items():
        path = vault / name
        if path.is_symlink() or path.parent.is_symlink() or not path.is_file():
            raise ValueError(f"Expected regular starter file {name}")
        data = path.read_bytes()
        if data.count(after.encode()) == 1:
            continue
        if data.count(before.encode()) != 1:
            raise ValueError(f"Expected empty starter setting in {name}")
        pending.append((path, data.replace(before.encode(), after.encode())))
    for path, data in pending:
        with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
            f.write(data)
        try:
            os.chmod(f.name, path.stat().st_mode & 0o777)
            os.replace(f.name, path)
        finally:
            Path(f.name).unlink(missing_ok=True)
    print(f"CLASS-SIGNUP capacity defaults applied to {len(pending)} files.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("vault", type=Path)
    apply(parser.parse_args().vault.resolve(strict=True))

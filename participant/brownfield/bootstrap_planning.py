"""Apply B3 planning inputs before Chat in a fresh, disposable Brownfield Vault."""
import argparse
import hashlib
import os
from pathlib import Path
import tempfile


PERIODS = [
    ("A", "2027-01-04", "2027-01-08", "0.3", "0.3"),
    ("B", "2027-01-11", "2027-01-15", "0.6", "0.4"),
    ("C", "2027-01-18", "2027-01-22", "0.6", "0.4"),
]


def table_edit(separator, rows):
    block = separator + "\n"
    return block + "\n", block + "".join("| " + " | ".join(row) + " |\n" for row in rows) + "\n"


def apply(vault, original=False):
    source = Path(__file__).parent / "Inbox/B3-團隊排程.md"
    expected = "0398bb3f8a8cb67acbc06c457d77deb720f7f5f5e8930804def6674e1f99a9fe" if original else "f4b4d97aba61bd550570a85556e988396a7dff0b23851fe08a5bcb2176fb8759"
    if hashlib.sha256(source.read_bytes()).hexdigest() != expected:
        raise ValueError("B3 changed; review the fixture allocations before use")
    iterations, people = [], []
    for sprint, (label, start, end, dev, qa) in enumerate(PERIODS, start=1):
        iterations.append([str(sprint), start, end, label])
        for person, role, fte in [("B3-DEV", "開發", dev), ("B3-QA", "測試", qa)]:
            people.append([person, role, str(sprint), "BOOK-PRINT", fte, "5", "0", "0.8", "0"])
    edits = {
        "00_Governance/Project.md": ('id: "PROJECT-NEW"\n', 'id: "BOOK-PRINT"\n'),
        "06_Delivery/Planning.md": ("as_of: null\n", "as_of: 2027-01-03\n"),
        "06_Delivery/Iterations.md": table_edit("|---|---|---|---|", iterations),
        "06_Delivery/People.md": table_edit("|---|---|---|---|---:|---:|---:|---:|---:|", people),
    }
    pending = []
    for name, (before, after) in edits.items():
        path = vault / name
        if path.is_symlink() or path.parent.is_symlink() or not path.is_file():
            raise ValueError(f"Expected a regular starter file: {name}")
        data = path.read_bytes()
        if after.encode() in data:
            continue
        if data.count(before.encode()) != 1:
            raise ValueError(f"Expected the empty starter setting in {name}; use a fresh Vault")
        pending.append((path, data.replace(before.encode(), after.encode())))
    for path, data in pending:
        with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
            tmp.write(data)
        try:
            os.chmod(tmp.name, path.stat().st_mode & 0o777)
            os.replace(tmp.name, path)
        finally:
            Path(tmp.name).unlink(missing_ok=True)
    print(f"BOOK-PRINT: {len(pending)} files updated. Run pm plan to check the three periods and both roles.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("vault", type=Path, help="freshly initialized disposable Vault")
    parser.add_argument("--original", action="store_true", help="Use only with the original B3 input")
    args = parser.parse_args()
    apply(args.vault.resolve(strict=True), args.original)

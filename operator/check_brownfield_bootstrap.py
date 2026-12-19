"""Check the native pm plan JSON from the fresh Brownfield Vault before Chat."""
import json
import math
import sys

result = json.load(sys.stdin)
forecast = result["forecast"]
assert result["successful"] and result["exit_code"] == 0
assert forecast["as_of"] == "2027-01-03" and forecast["items"] == []
assert [(p["sprint"], p["start"], p["end"]) for p in forecast["periods"]] == [
    (1, "2027-01-04", "2027-01-08"),
    (2, "2027-01-11", "2027-01-15"),
    (3, "2027-01-18", "2027-01-22"),
]
expected = {"開發": [1.2, 2.4, 2.4], "測試": [1.2, 1.6, 1.6]}
caps = forecast["caps"]
assert len(caps) == 6
assert {(c["sprint"], c["role"]) for c in caps} == {
    (n, role) for n in (1, 2, 3) for role in expected
}
for c in caps:
    assert math.isclose(c["capacity"], expected[c["role"]][c["sprint"] - 1])
    assert c["items"] == [] and c["effort"] == 0
print("Brownfield bootstrap verified: three periods, six role allocations, zero PBIs.")

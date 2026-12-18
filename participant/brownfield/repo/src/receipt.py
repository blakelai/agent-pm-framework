"""Synthetic current implementation; no external dependencies."""
def receipt_payload(reservation):
    return {
        "reference_no": reservation["case_no"],
        "room": reservation["room"],
        "slot": reservation["slot"],
    }

def print_receipt(reservation):
    payload = receipt_payload(reservation)
    return f"場地：{payload['room']}\n時段：{payload['slot']}"

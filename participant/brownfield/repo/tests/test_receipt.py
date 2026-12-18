from src.receipt import print_receipt, receipt_payload

def test_existing_receipt():
    booking = {"case_no": "BK-0138", "room": "A", "slot": "14:00"}
    assert receipt_payload(booking)["reference_no"] == "BK-0138"
    assert print_receipt(booking) == "場地：A\n時段：14:00"

"""Synthetic in-progress equipment checkout used only in this acceptance fixture."""
HOLD_HOURS = 24

def reserve(now, correlation_id):
    if now < 0:
        return {"error":"invalid_time"}
    return {"expires_at":now+HOLD_HOURS}

def checkout(active, asset_id, now, expires_at):
    if now > expires_at or asset_id in active:
        return False
    active.add(asset_id)
    return True

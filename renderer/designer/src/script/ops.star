"""Compose native brushes. Regions are data, and selections are snapshots."""

def solid(a, b, *openings):
    """A closed cuboid minus any door, window or courtyard regions."""
    region = {"type": "box", "from": a, "to": b}
    if openings:
        return {"type": "difference", "regions": [region] + list(openings)}
    return region

def pick(name, region, mask={}):
    """Freeze matching coordinates for reuse, even after repainting."""
    brush({"op": "select", "name": name, "region": region, "mask": mask})
    return name

def gradient(region, states, start, end, mask={}):
    """Paint a clamped palette along the vector from start to end."""
    field = {"type": "linear", "from": start, "to": end}
    pattern = {"type": "field", "states": states, "field": field}
    return brush({"op": "fill", "pattern": pattern, "region": region, "mask": mask})

def repeat(name, region, pivot, origin, count, step, turn=0, mask={}):
    """Stamp a source region at evenly spaced anchors, ignoring source air."""
    brush({"op": "copy", "clipboard": name, "region": region, "pivot": pivot, "skip_air": True})
    return brush({
        "op": "clone", "clipboard": name, "to": origin, "count": count,
        "step": step, "turn": turn, "mask": mask,
    })

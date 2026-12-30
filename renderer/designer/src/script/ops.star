"""Compose native brushes. Regions are data, and selections are snapshots."""

def state(base, **properties):
    """Spell a partial state deterministically. normalize_state fills defaults."""
    if not properties:
        return base
    fields = [k + "=" + str(properties[k]).lower() for k in sorted(properties)]
    return base + "[" + ",".join(fields) + "]"

def door(x, y, z, facing, wood="spruce", hinge="left"):
    """Place both halves through the current layer, honoring protection."""
    for offset, half in enumerate(("lower", "upper")):
        put(x, y + offset, z, state(wood + "_door", facing=facing, hinge=hinge, half=half))

def overlay(rows):
    """Apply ordered [x, y, z, state] rows from a parameter or generator."""
    for x, y, z, block in rows:
        put(x, y, z, normalize_state(block))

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

def assert_walkable(start, end, via=[], radius=0, min_y=None, max_y=None, path=False,
                    max_step=None, min_clearance=None, allow_jump=None, width=None):
    """Check a route on the composed design. Via points are visited in order."""
    report = inspect({
        "op": "walk", "points": [start] + list(via) + [end],
        "radius": radius, "path": path, "minY": min_y, "maxY": max_y,
        "maxStep": max_step, "minClearance": min_clearance, "allowJump": allow_jump,
        "width": width,
    })
    for leg in report["segments"]:
        if not leg["reachable"]:
            fail("unreachable route segment", leg)
    return report

def assert_clearance(points, width=1, height=2, tolerance=0.5, flat_ends=False):
    """Require the entire strip to have a floor and sufficient headroom."""
    report = inspect({
        "op": "corridor", "points": points, "width": width, "height": height,
        "tolerance": tolerance, "flatEnds": flat_ends, "errorsOnly": True,
    })
    if report["failures"]:
        fail("insufficient clearance", report["samples"][0])
    return report

def assert_supported(connected=False, strict=False, limit=40):
    """Check changed cells and their neighbors, optionally rejecting warnings."""
    report = inspect({"op": "check", "connected": connected, "limit": limit})
    if report["errors"] or (strict and report["warnings"]):
        fail("invalid placement", report["issues"][:3])
    return report

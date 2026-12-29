"""Inspect vertical sections across a proposed path. Uses walk.py collision rules.

Coordinates denote the feet. Sweep a round-ended strip of the given width
along each segment, keeping separate visits at grade-separated crossings.
List exposed floors and their clearances, including the first obstruction.
This is a geometric inspection, not a pathfinding or physics simulation.
"""
import argparse
import json
from math import ceil, floor, hypot, isfinite
from pathlib import Path
import sys

if __package__:
    from .inspect_site import inspection
    from .walk import CLEAR, Walk, coordinate, profile
else:
    from inspect_site import inspection
    from walk import CLEAR, Walk, coordinate, profile


def strip(a, b, width, flat=False):
    """Yield columns by projected station and signed lateral offset in blocks."""
    x0, y0, z0 = a
    x1, y1, z1 = b
    dx, dz = x1 - x0, z1 - z0
    length = hypot(dx, dz)
    if not length:
        raise ValueError("a segment needs horizontal extent")
    # Visit a thin band, even for a long diagonal. Ties on a half-width
    # boundary are excluded. Odd integral widths give symmetrical lane counts.
    flip = abs(dz) > abs(dx)
    du, dv = (dz, dx) if flip else (dx, dz)
    u0, v0 = (z0, x0) if flip else (x0, z0)
    radius = width / 2
    reach = ceil(radius * length / abs(du))
    for u in range(min(0, du) - reach, max(0, du) + reach + 1):
        mid = round(u * dv / du)
        for v in range(mid - reach, mid + reach + 1):
            i, k = (v, u) if flip else (u, v)
            t = (i * dx + k * dz) / (dx * dx + dz * dz)
            if flat and not 0 <= t <= 1:
                continue
            t = min(1.0, max(0.0, t))
            if hypot(i - t * dx, k - t * dz) < radius:
                yield (t * length, (k * dx - i * dz) / length,
                       x0 + i, y0 + t * (y1 - y0), z0 + k)


def surfaces(walk, x, z):
    """Measure spans from the top down. An open end gives only a lower bound."""
    stop = walk.y1
    ceiling = None
    layers = []
    for y in range(walk.y1 - 1, walk.y0 - 1, -1):
        block = walk.block(x, y, z)
        if block is None:
            return []
        kind = profile(block)
        if kind == CLEAR:
            continue
        if kind > 0 and stop > y + 1:
            foot = y + kind / 2
            layers.append(dict(foot=foot, floor=block, clearance=stop - foot,
                               stop=stop, ceiling=ceiling))
        stop, ceiling = y, block
    return layers


def inspect(site, points, width=1, height=2, tolerance=0.5, layers=False, flat=False):
    """Check a grade line without allowing pathfinding to bypass a conflict."""
    if len(points) < 2:
        raise ValueError("supply at least two points")
    if not all(isfinite(n) for n in (width, height, tolerance)) or (
            width < 1 or height <= 0 or tolerance < 0):
        raise ValueError("expected finite width >= 1, height > 0, tolerance >= 0")
    walk = Walk(site)
    samples = []
    distance = 0
    columns = {}
    for leg, (a, b) in enumerate(zip(points, points[1:])):
        for s, offset, x, target, z in sorted(strip(a, b, width, flat)):
            key = x, z
            if key not in columns:
                columns[key] = surfaces(walk, x, z)
            options = columns[key]
            nearest = min(options, key=lambda f: abs(f["foot"] - target), default=None)
            problem = None
            if (walk.block(x, ceil(target) - 1, z) is None or
                    target + height > walk.y1):
                problem = "outside"
            elif nearest is None or abs(nearest["foot"] - target) > tolerance + 1e-9:
                problem = "grade"
            elif nearest["clearance"] < height:
                problem = "outside" if nearest["ceiling"] is None else "obstruction"
            row = dict(leg=leg, station=round(distance + s, 4), offset=round(offset, 4),
                       x=x, z=z, expected=round(target, 4), surface=nearest, problem=problem)
            if layers:
                row["layers"] = options
            if problem:
                row["atFoot"] = walk.block(x, floor(target), z)
                row["below"] = walk.block(x, ceil(target) - 1, z)
            samples.append(row)
        distance += hypot(b[0] - a[0], b[2] - a[2])
    failures = sum(bool(item["problem"]) for item in samples)
    return dict(width=width, height=height, tolerance=tolerance, length=round(distance, 4),
                columns=len(columns), failures=failures, samples=samples)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("snapshot", type=Path)
    parser.add_argument("--plan", type=Path)
    parser.add_argument("--point", type=coordinate, action="append", required=True,
                        metavar="X,Y,Z", help="repeat in route order, use --point=-1,65,0 for negative X")
    parser.add_argument("--width", type=float, default=1)
    parser.add_argument("--height", type=float, default=2)
    parser.add_argument("--tolerance", type=float, default=0.5)
    parser.add_argument("--flat-ends", action="store_true",
                        help="truncate each sweep at endpoint cross sections, e.g. on steep ramps")
    parser.add_argument("--layers", action="store_true", help="include all exposed levels")
    parser.add_argument("--errors-only", action="store_true")
    opts = parser.parse_args(argv)
    try:
        with inspection(opts.snapshot, opts.plan) as site:
            result = inspect(site, opts.point, opts.width, opts.height, opts.tolerance,
                             opts.layers, opts.flat_ends)
    except (OSError, EOFError, KeyError, ValueError, TypeError) as error:
        parser.error(str(error))
    if opts.errors_only:
        result["samples"] = [r for r in result["samples"] if r["problem"]]
    print(json.dumps(result, ensure_ascii=False))
    return int(bool(result["failures"]))


if __name__ == "__main__":
    sys.exit(main())

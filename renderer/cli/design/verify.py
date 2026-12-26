"""Verify every block in a pair of equally sized --prepare snapshots.

Compare logical states, not palette indices. Lighting is deliberately ignored:
the exporter invalidates stale light arrays for vanilla to recompute.
"""
import argparse
from array import array
import json
from pathlib import Path

if __package__:
    from .siteplan import Site
else:
    from siteplan import Site


def verify(before, after, plan):
    if (before.size, before.origin, before.version) != (after.size, after.origin, after.version):
        raise ValueError("different selection or world versions")

    # Both snapshots were decoded with defaults filled. Map aliases for repeated
    # palette entries to one id so changes in MCA storage order are immaterial.
    ids = {}
    def indices(site):
        mapping = [ids.setdefault(state, len(ids)) for state in site.palette]
        return array("I", (mapping[i] for i in site.cells[::2]))

    expected, actual = indices(before), indices(after)
    sx, _, sz = before.size
    ox, oy, oz = before.origin
    before.overlay(plan)
    for (x, y, z), state in before.changes.items():
        index = x-ox + sx * (z-oz + sz * (y-oy))
        expected[index] = ids.setdefault(state, len(ids))

    errors = []
    count = 0
    if expected != actual:
        values = list(ids)
        for i, (a, b) in enumerate(zip(expected, actual)):
            if a == b:
                continue
            count += 1
            if len(errors) < 8:
                errors.append({"at": [ox+i%sx, oy+i//(sx*sz), oz+i//sx%sz],
                               "expected": values[a], "actual": values[b]})
    positions_match = before.entities == after.entities
    return {"equal": count == 0 and positions_match, "volume": len(actual),
            "changes": len(before.changes), "mismatches": count, "examples": errors,
            "blockEntityPositionsMatch": positions_match, "blockEntities": len(after.entities)}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("original", type=Path)
    parser.add_argument("exported", type=Path)
    parser.add_argument("--plan", required=True, type=Path)
    args = parser.parse_args()
    try:
        result = verify(Site(args.original), Site(args.exported), json.loads(args.plan.read_bytes())["changes"])
    except (OSError, EOFError, KeyError, ValueError, TypeError) as error:
        parser.error(str(error))
    print(json.dumps(result))
    return 0 if result["equal"] else 1


if __name__ == "__main__":
    raise SystemExit(main())

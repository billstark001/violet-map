"""Static survival checks for a changes plan over a --prepare snapshot.

python check.py SNAPSHOT --plan plan.json [--limit 30] [--strict] [--connected]

Only changed cells and affected neighbors are inspected. This approximates
vanilla support faces and local fluid outlets, without simulating ticks, block
updates, placement order, fire spread, full liquid flow, or redstone. Warnings
are review suggestions. Exit 1 on errors (also warnings in strict mode).
"""
import argparse
from collections import Counter
from functools import cache
import json
from pathlib import Path
import sys

if __package__:
    from .siteplan import AIR, DIRECTIONS, PLANTS, Site, name
else:
    from siteplan import AIR, DIRECTIONS, PLANTS, Site, name


SIDES = {face: (dx, 0, dz) for face, (dx, dz) in DIRECTIONS.items()}
OFFSETS = dict(SIDES, up=(0, 1, 0), down=(0, -1, 0))
OPPOSITE = dict(north="south", south="north", east="west", west="east", up="down", down="up")
FLOW = {"water", "lava"}
FALLING = set("sand red_sand gravel anvil chipped_anvil damaged_anvil suspicious_sand suspicious_gravel dragon_egg".split())
FLOWERS = set("""
poppy dandelion cornflower azure_bluet oxeye_daisy allium lily_of_the_valley
blue_orchid sunflower rose_bush peony lilac short_grass tall_grass fern large_fern
pink_petals wildflowers open_eyeblossom closed_eyeblossom torchflower
""".split())
SOIL = set("dirt grass_block podzol coarse_dirt rooted_dirt moss_block pale_moss_block mud mycelium farmland".split())
FRAGILE = PLANTS | FLOWERS | {"fire", "soul_fire", "vine", "redstone_wire", "wall_torch"}


def neighbor(pos, face):
    return tuple(a + b for a, b in zip(pos, OFFSETS[face]))


def family(kind):
    if kind.endswith("_wall"):
        return "wall"
    if kind.endswith("_fence"):
        return "nether" if kind == "nether_brick_fence" else "wood"
    if kind.endswith(("glass_pane", "_bars")):
        return "pane"
    return None


def supported(kind, props, face, center=False):
    """Approximate the face exposed by the support block toward the fixture."""
    if kind in AIR or kind in FRAGILE or kind in FLOW:
        return False
    if family(kind) or kind.endswith("_chain") or kind == "chain":
        return center and face in ("up", "down") and props.get("axis", "y") == "y"
    if kind.endswith("_slab"):
        slab = props.get("type", "bottom")
        return slab == "double" or face == ("up" if slab == "top" else "down")
    if kind.endswith("_stairs"):
        if face in SIDES:
            return props.get("facing") == face and not props.get("shape", "").startswith("outer")
        return face == ("up" if props.get("half") == "top" else "down")
    if kind.endswith("_trapdoor"):
        return props.get("open") != "true" and face == ("up" if props.get("half") == "top" else "down")
    if kind in {"campfire", "soul_campfire", "farmland", "dirt_path"}:
        return face == "down"
    return kind not in {"ladder", "flower_pot", "lantern", "chest", "end_rod"} and not kind.endswith((
        "_lantern", "_door", "_fence_gate", "_carpet", "_pressure_plate", "_sign",
        "_banner", "_button", "_torch", "_sapling", "_tulip",
    ))


def check(site, limit=40, connected=False):
    changes = site.changes
    affected = set(changes)
    for pos in changes:
        affected.update(neighbor(pos, face) for face in OFFSETS)
    counts = Counter()
    issues = []

    @cache
    def parse(block):
        key = name(block).removeprefix("minecraft:")
        props = site.defaults.get(key, {}).copy()
        text = block.partition("[")[2].rstrip("]")
        if text:
            props.update(pair.split("=", 1) for pair in text.split(","))
        return key, props

    @cache
    def read(pos):
        if any(not 0 <= v - lo < size for v, lo, size in zip(pos, site.origin, site.size)):
            return None, {}
        return parse(site.get(*pos))

    def issue(code, pos, other, severity="error"):
        counts[severity, code] += 1
        if limit == 0 or len(issues) < limit:
            issues.append({"severity": severity, "code": code, "at": list(pos),
                           "state": site.get(*pos), "neighbor": list(other),
                           "neighborState": site.get(*other) if read(other)[0] else None})

    for pos in sorted(affected):
        kind, props = read(pos)
        if not kind or kind in AIR:
            continue
        new = pos in changes

        def affected_by(side):
            return new or neighbor(pos, side) in changes

        def fixture(side, code, center=False):
            other = neighbor(pos, side)
            if not affected_by(side):
                return
            base, state = read(other)
            if not base:
                issue("outside_snapshot", pos, other, "warning")
            elif not supported(base, state, OPPOSITE[side], center):
                issue(code, pos, other)

        below = neighbor(pos, "down")
        floor, _ = read(below)
        if kind == "lantern" or kind.endswith("_lantern"):
            fixture("up" if props.get("hanging") == "true" else "down", "lantern_support", True)
        elif kind in {"ladder", "wall_torch", "soul_wall_torch", "redstone_wall_torch"}:
            facing = props.get("facing")
            if facing not in SIDES:
                issue("invalid_facing", pos, pos)
            else:
                fixture(OPPOSITE[facing], "wall_backing")
        elif kind.endswith("_pressure_plate") or kind in {"torch", "redstone_torch", "soul_torch"}:
            fixture("down", "center_support", True)
        elif kind.endswith("_door"):
            lower = props.get("half") == "lower"
            side = "up" if lower else "down"
            other = neighbor(pos, side)
            peer, peer_props = read(other)
            if lower:
                fixture("down", "door_floor")
            if affected_by(side) and (peer != kind or peer_props.get("half") != ("upper" if lower else "lower")
                                      or any(props.get(k) != peer_props.get(k) for k in ("facing", "hinge", "open", "powered"))):
                if lower or peer != kind or peer_props.get("half") != "lower":
                    issue("door_halves", pos, other)
            if lower and props.get("facing") in SIDES:
                dx, dz = DIRECTIONS[props["facing"]]
                right = pos[0] - dz, pos[1], pos[2] + dx
                r, p = read(right)
                if ((new or right in changes) and r == kind and p.get("half") == "lower"
                        and p.get("facing") == props["facing"]
                        and (props.get("hinge") != "left" or p.get("hinge") != "right")):
                    issue("paired_door_hinges", pos, right, "warning")
        elif affected_by("down"):
            if kind in FALLING or kind.endswith("_concrete_powder"):
                if floor in AIR | FLOW | FRAGILE:
                    issue("gravity", pos, below)
            elif kind.endswith("_carpet") and floor in AIR:
                issue("carpet_support", pos, below)
            elif kind in FLOWERS or kind.endswith(("_tulip", "_sapling")):
                if props.get("half") == "upper":
                    if floor != kind:
                        issue("plant_halves", pos, below)
                elif floor and floor not in SOIL:
                    issue("plant_soil", pos, below)

        # Shared edges are checked once, including a stale connection on
        # the unchanged side of a newly placed fence, wall or pane.
        group = family(kind)
        if group:
            for side in SIDES:
                other = neighbor(pos, side)
                if not new and other not in changes:
                    continue
                peer, p = read(other)
                if not peer:
                    continue
                other_group = family(peer)
                if other_group:
                    if pos > other:
                        continue
                    connection = group == other_group or {group, other_group} == {"pane", "wall"}
                    if (props.get(side) in ("true", "low", "tall")) != connection or (
                        p.get(OPPOSITE[side]) in ("true", "low", "tall")
                    ) != connection:
                        issue("connection_pair", pos, other)
                else:
                    linked = props.get(side) in ("true", "low", "tall")
                    if peer in AIR | FLOW:
                        if linked:
                            issue("dangling_connection", pos, other)
                        continue
                    # A stair can present a full back face. Gates attach
                    # only perpendicular to their opening direction.
                    if peer.endswith("_fence_gate"):
                        reverse = p.get("facing")
                        connection = group != "pane" and reverse not in (side, OPPOSITE[side])
                    else:
                        connection = (supported(peer, p, OPPOSITE[side])
                                      and not peer.endswith("_leaves")
                                      and peer not in {"barrier", "carved_pumpkin", "jack_o_lantern", "melon", "pumpkin", "shulker_box"})
                    if linked != connection:
                        issue("connection_face", pos, other, "warning")
        if kind in FLOW or props.get("waterlogged") == "true":
            for side in ("down", *SIDES):
                other = neighbor(pos, side)
                if not new and other not in changes:
                    continue
                if read(other)[0] in AIR:
                    # Ignore a pre-existing exposed edge if neither its fluid
                    # nor the opening is newly introduced by the plan.
                    old, before = parse(site.original(*pos))
                    if ((old == kind and old in FLOW or before.get("waterlogged") == "true")
                            and name(site.original(*other)) in AIR):
                        continue
                    issue("fluid_outlet", pos, other, "warning")

    if connected:
        # A styling aid, not a gravity rule. Require a path of face-adjacent
        # new blocks to unchanged terrain or a retained building.
        ignore = AIR | FLOW | FRAGILE | {"wheat", "carrots", "potatoes", "beetroots"}
        def structural(pos):
            kind = read(pos)[0]
            return kind and kind not in ignore and not kind.endswith(("_leaves", "_carpet"))

        remaining = {pos for pos in changes if structural(pos)}
        for seed in sorted(remaining):
            if seed not in remaining:
                continue
            remaining.remove(seed)
            group = [seed]
            anchored = False
            for pos in group:
                for side in OFFSETS:
                    other = neighbor(pos, side)
                    if other in remaining:
                        remaining.remove(other)
                        group.append(other)
                    elif not anchored and other not in changes and structural(other):
                        anchored = True
            if not anchored:
                counts["warning", "detached_group"] += 1
                if limit == 0 or len(issues) < limit:
                    issues.append({"severity": "warning", "code": "detached_group", "at": list(seed),
                                   "state": site.get(*seed), "blocks": len(group)})

    return {
        "changed": len(changes),
        "errors": sum(n for (severity, _), n in counts.items() if severity == "error"),
        "warnings": sum(n for (severity, _), n in counts.items() if severity == "warning"),
        "counts": {code: count for (_, code), count in sorted(counts.items())},
        "issues": issues, "omitted": sum(counts.values()) - len(issues),
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("snapshot", type=Path)
    parser.add_argument("--plan", required=True, type=Path)
    parser.add_argument("--limit", type=int, default=40, help="maximum issue samples, 0 for all")
    parser.add_argument("--strict", action="store_true", help="also return exit code 1 on warnings")
    parser.add_argument("--connected", action="store_true", help="warn on detached structural groups")
    args = parser.parse_args(argv)
    if args.limit < 0:
        parser.error("limit must be non-negative")
    try:
        site = Site(args.snapshot)
        site.overlay(json.loads(args.plan.read_bytes())["changes"])
        result = check(site, args.limit, args.connected)
    except (OSError, EOFError, KeyError, ValueError, TypeError) as error:
        parser.error(str(error))
    print(json.dumps(result, ensure_ascii=False))
    return int(bool(result["errors"] or args.strict and result["warnings"]))


if __name__ == "__main__":
    sys.exit(main())

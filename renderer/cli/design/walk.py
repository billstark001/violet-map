"""Check consecutive walking routes in a --prepare snapshot or violet-volume grid, optionally with a plan.

python walk.py SNAPSHOT --point 126,64,359 --point 184,71,349 --radius 2

Each step enters a cardinally adjacent column. A player can open wooden/copper
doors, climb or drop one block, and needs two clear blocks, also while stepping
up. Slabs have half-block precision. A stair uses its high edge, paths use
the nominal block top, and thin decorations are approximated. No swimming,
ladders, gap jumps, diagonal squeezing, entity collisions or redstone simulation.
Exit status is 0 for connected routes, 1 for a failed check, 2 for bad input.
"""
import argparse
from functools import cache
from heapq import heappop, heappush
import json
from math import ceil, floor, isfinite
from pathlib import Path
import sys

if __package__:
    from .inspect_site import inspection
    from .siteplan import AIR, DIRECTIONS, Site, name
else:
    from inspect_site import inspection
    from siteplan import AIR, DIRECTIONS, Site, name


# Relative surface heights in half blocks. An obstacle is neither a floor
# nor safe to pass through. Do not treat a wall or fence as a jumpable cube.
OBSTACLE, CLEAR, HALF, FULL = -1, 0, 1, 2
PASSABLE = AIR | set("""
short_grass tall_grass fern large_fern dead_bush dandelion poppy azure_bluet
cornflower oxeye_daisy sunflower lilac rose_bush peony sugar_cane torch
wall_torch redstone_wire tripwire rail grass firefly_bush wildflowers
pink_petals leaf_litter vine ladder light wheat carrots beetroots potatoes
""".split())
UNSAFE = set("""
water lava bubble_column powder_snow magma_block cactus sweet_berry_bush
wither_rose cobweb fire soul_fire campfire soul_campfire pointed_dripstone
iron_bars lightning_rod bamboo stonecutter end_rod nether_portal
end_portal end_gateway water_cauldron lava_cauldron seagrass tall_seagrass
kelp kelp_plant chain lantern soul_lantern flower_pot barrier
""".split())


@cache
def profile(block):
    kind = name(block).removeprefix("minecraft:")
    if "waterlogged=true" in block or kind in UNSAFE:
        return OBSTACLE
    if kind.endswith("_door"):
        return CLEAR if kind != "iron_door" or "open=true" in block else OBSTACLE
    if kind.endswith("_fence_gate"):
        return CLEAR if "open=true" in block else OBSTACLE
    if kind.endswith(("_wall", "_fence", "_pane", "_bars", "_chain", "_lantern", "_trapdoor")):
        return OBSTACLE
    if kind in PASSABLE or kind.endswith((
        "_torch", "_sign", "_banner", "_button", "_pressure_plate", "_rail",
        "_carpet", "_tulip", "_sapling",
    )):
        return CLEAR
    if kind.endswith("_slab"):
        return FULL if "type=double" in block or "type=top" in block else HALF
    if kind == "snow":
        return HALF if any(f"layers={n}" in block for n in range(5, 9)) else CLEAR
    return FULL


def coordinate(raw):
    try:
        x, y, z = raw.split(",")
        y = float(y)
        if not isfinite(y) or not (2 * y).is_integer():
            raise ValueError
        return int(x), int(y) if y.is_integer() else y, int(z)
    except ValueError:
        raise argparse.ArgumentTypeError("expected x,y,z with integral x,z and whole or half y") from None


class Walk:
    """Search immutable terrain. Internal nodes name a supporting block, not air."""

    def __init__(self, site, min_y=None, max_y=None):
        self.site = site
        self.x0, self.y0, self.z0 = site.origin
        sx, sy, sz = site.size
        self.x1, self.y1, self.z1 = self.x0 + sx, self.y0 + sy, self.z0 + sz
        self.low = self.y0 if min_y is None else min_y
        self.high = self.y1 - 1 if max_y is None else max_y
        if self.low > self.high:
            raise ValueError("min-y exceeds max-y")
        self.heights = {}

    def block(self, x, y, z):
        if self.x0 <= x < self.x1 and self.y0 <= y < self.y1 and self.z0 <= z < self.z1:
            return self.site.get(x, y, z)
        return None

    def clear(self, x, y, z):
        block = self.block(x, y, z)
        return block is not None and profile(block) == CLEAR

    def feet(self, node):
        """Return absolute foot elevation, or None for an invalid stance."""
        if node not in self.heights:
            x, b, z = node
            block = self.block(x, b, z)
            h = profile(block) if block is not None else OBSTACLE
            y = b + (1 if h == FULL else 0.5)
            valid = (h > 0 and self.low <= y < self.high + 1
                     and self.clear(x, b + 1, z) and self.clear(x, b + 2, z))
            self.heights[node] = y if valid else None
        return self.heights[node]

    def position(self, node):
        return [node[0], self.feet(node), node[2]]

    def nearby(self, point, radius):
        """Pick the closest walkable stance once, shared by consecutive legs."""
        x, y, z = point
        candidates = []
        for dx in range(-radius, radius + 1):
            for dz in range(-radius, radius + 1):
                distance = dx * dx + dz * dz
                if distance > radius * radius:
                    continue
                for b in range(floor(y) - 1 - radius, floor(y) + radius + 1):
                    node = x + dx, b, z + dz
                    h = self.feet(node)
                    # A whole Y names the player's foot cell, including a slab.
                    if h is not None and abs((floor(h) if y == floor(y) else h) - y) <= radius:
                        candidates.append((distance + (h - y) ** 2, node))
        return min(candidates)[1] if candidates else None

    def neighbors(self, node):
        x, b, z = node
        y = self.feet(node)
        for dx, dz in DIRECTIONS.values():
            for step in (0, 1, -1):
                nxt = x + dx, b + step, z + dz
                h = self.feet(nxt)
                if h is None or abs(y - h) > 1:
                    continue
                # The lower column must also fit the player's raised head.
                if h != y:
                    low = node if y < h else nxt
                    if not self.clear(low[0], ceil(max(y, h)) + 1, low[2]):
                        continue
                yield nxt

    def diagnose(self, point):
        """Expose local ground/body/head states without inferring collision meshes."""
        x, y, z = point
        y = floor(y)
        return {
            "footCell": [x, y, z],
            "below": self.block(x, y - 1, z),
            "feet": self.block(x, y, z),
            "head": self.block(x, y + 1, z),
            "above": self.block(x, y + 2, z),
        }

    def route(self, start, goal, include_path=False):
        if start is None or goal is None:
            return {"reachable": False, "steps": None, "reason": "no_safe_endpoint"}

        def lower_bound(node):
            # At most one horizontal step and one vertical block per move.
            return max(abs(node[0] - goal[0]) + abs(node[2] - goal[2]), abs(node[1] - goal[1]))

        cost = {start: 0}
        parent = {}
        best = start
        queue = [(lower_bound(start), 0, start)]
        while queue:
            _, negative_cost, node = heappop(queue)
            if -negative_cost != cost[node]:
                continue
            if lower_bound(node) < lower_bound(best):
                best = node
            if node == goal:
                result = {"reachable": True, "steps": cost[node]}
                if include_path:
                    path = [self.position(node)]
                    while node != start:
                        node = parent[node]
                        path.append(self.position(node))
                    result["path"] = path[::-1]
                return result
            for nxt in self.neighbors(node):
                steps = cost[node] + 1
                if nxt in cost and cost[nxt] <= steps:
                    continue
                cost[nxt] = steps
                if include_path:
                    parent[nxt] = node
                heappush(queue, (steps + lower_bound(nxt), -steps, nxt))
        x, y, z = self.position(best)
        return {
            "reachable": False, "steps": None, "reason": "disconnected",
            "nearestReachable": [x, y, z], "visited": len(cost),
            "surroundings": {d: self.diagnose((x + dx, y, z + dz))
                             for d, (dx, dz) in DIRECTIONS.items()},
        }

    def check(self, points, radius=0, include_path=False):
        nodes = [self.nearby(p, radius) for p in points]
        details = []
        for p, node in zip(points, nodes):
            actual = self.position(node) if node is not None else None
            item = {"requested": list(p), "actual": actual}
            if actual != list(p):
                item["atRequest"] = self.diagnose(p)
            details.append(item)
        legs = [{"from": i, "to": i + 1, **self.route(a, b, include_path)}
                for i, (a, b) in enumerate(zip(nodes, nodes[1:]))]
        return {
            "reachable": all(leg["reachable"] for leg in legs),
            "model": "cardinal steps, one-block jumps, two-block clearance, stairs at high edge",
            "radius": radius, "footCellY": [self.low, self.high],
            "points": details, "segments": legs,
        }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("snapshot", type=Path)
    parser.add_argument("--point", type=coordinate, action="append", required=True, metavar="X,Y,Z",
                        help="foot cell in world coordinates, repeat in route order")
    parser.add_argument("--radius", type=int, choices=range(5), default=0,
                        help="nearest safe waypoint within horizontal radius and vertical tolerance")
    parser.add_argument("--min-y", type=int, help="lowest permitted foot cell (inclusive)")
    parser.add_argument("--max-y", type=int, help="highest permitted foot cell (inclusive)")
    parser.add_argument("--plan", type=Path, help="overlay a changes JSON in memory before checking")
    parser.add_argument("--path", action="store_true", help="include the coordinates of each step")
    # argparse otherwise treats a negative X followed by commas as another option.
    args = list(sys.argv[1:] if argv is None else argv)
    for i in range(len(args) - 2, -1, -1):
        if args[i] == "--point" and args[i + 1].startswith("-") and "," in args[i + 1]:
            args[i:i + 2] = ["--point=" + args[i + 1]]
    options = parser.parse_args(args)
    if len(options.point) < 2:
        parser.error("supply at least two points")
    try:
        with inspection(options.snapshot, options.plan) as site:
            report = Walk(site, options.min_y, options.max_y).check(
                options.point, options.radius, options.path)
    except (OSError, EOFError, KeyError, ValueError, TypeError) as error:
        parser.error(str(error))
    print(json.dumps(report, ensure_ascii=False))
    return 0 if report["reachable"] else 1


if __name__ == "__main__":
    sys.exit(main())

"""Deterministic, dependency-free brushes for violet-renderer --prepare snapshots."""
from array import array
from collections import Counter
import csv
import json
from pathlib import Path
import sys

DIRECTIONS = {"north": (0, -1), "south": (0, 1), "east": (1, 0), "west": (-1, 0)}
AIR = {"air", "cave_air", "void_air"}
PLANTS = set("short_grass tall_grass fern large_fern dandelion poppy azure_bluet cornflower oxeye_daisy sugar_cane seagrass tall_seagrass snow torch".split())
GROUND = set("dirt grass_block podzol coarse_dirt gravel sand stone granite diorite andesite dirt_path clay rooted_dirt copper_ore".split())
SOFT = AIR | PLANTS | GROUND | {"water"}


def state(base, **properties):
    if not properties:
        return base
    return base + "[" + ",".join(f"{k}={str(v).lower()}" for k, v in sorted(properties.items())) + "]"


def name(block):
    return block.partition("[")[0]


def span(a, b):
    return range(min(a, b), max(a, b) + 1)


class Site:
    """All coordinates are absolute. Plan construction never writes to a world."""

    def __init__(self, snapshot):
        d = Path(snapshot)
        doc = json.loads((d / "scene.json").read_bytes())
        self.origin = doc["origin"]
        self.size = doc["size"]
        self.version = doc["worldDataVersion"]
        self.cells = array("H")
        with (d / "cells.bin").open("rb") as f:
            self.cells.fromfile(f, 2 * self.size[0] * self.size[1] * self.size[2])
        if sys.byteorder != "little":
            self.cells.byteswap()
        self.palette = [state(p["name"].removeprefix("minecraft:"), **p.get("properties", {}))
                        for p in doc["palette"]]
        self.entities = {tuple(e["position"]) for e in doc["blockEntities"]}
        self._init_brushes()

    def _init_brushes(self):
        self.reserves = []
        self.changes = {}
        self.owner = {}
        self.phase = "main"
        self.defaults = {}
        table = Path(__file__).resolve().parents[2] / "data" / "blocks.tsv"
        lines = iter(table.read_text(encoding="utf8").splitlines())
        columns = next(lines).removeprefix("# ").split("\t")
        name_idx, defaults_idx = columns.index("name"), columns.index("defaults")
        for line in lines:
            if not line or line.startswith("#"):
                continue
            fields = line.split("\t")
            key, props = fields[name_idx], fields[defaults_idx]
            self.defaults[key] = {} if props == "-" else dict(a.split("=") for a in props.split(","))

    def original(self, x, y, z):
        sx, sy, sz = self.size
        i, j, k = x-self.origin[0], y-self.origin[1], z-self.origin[2]
        if not (0 <= i < sx and 0 <= j < sy and 0 <= k < sz):
            raise ValueError(f"outside selection {(x, y, z)}")
        return self.palette[self.cells[2 * (i + sx * (k + sz * j))]]

    def get(self, x, y, z):
        return self.changes.get((x, y, z)) or self.original(x, y, z)

    def at(self, x, y, z):
        return name(self.get(x, y, z))

    def protect(self, label, a, b):
        self.reserves.append((label, tuple(span(i, j) for i, j in zip(a, b))))

    def put(self, x, y, z, block, *, only=None):
        pos = x, y, z
        initial = self.original(*pos)
        if only is not None and self.at(*pos) not in only:
            return False
        if block == self.get(*pos):
            return True
        if pos in self.entities:
            raise ValueError(f"{self.phase}: protected block entity {pos}")
        for label, (xs, ys, zs) in self.reserves:
            if x in xs and y in ys and z in zs:
                raise ValueError(f"{self.phase}: inside {label} {pos}")
        if block == initial:
            self.changes.pop(pos, None)
            self.owner.pop(pos, None)
        else:
            self.changes[pos] = block
            self.owner[pos] = self.phase
        return True

    def box(self, a, b, block, *, only=None):
        xs, ys, zs = [span(i, j) for i, j in zip(a, b)]
        for x in xs:
            for y in ys:
                for z in zs:
                    self.put(x, y, z, block, only=only)

    def surface(self, x, z, start, *, ignore=AIR | PLANTS):
        for y in range(start, self.origin[1]-1, -1):
            if self.at(x, y, z) not in ignore:
                return y
        raise ValueError(f"no ground under {x},{z}")

    def footing(self, x, y, z, block="cobblestone", limit=16):
        for d in range(limit + 1):
            if self.at(x, y-d, z) not in AIR | PLANTS | {"water"}:
                return
            self.put(x, y-d, z, block)
        raise ValueError(f"no bearing surface under {x},{y},{z}")

    def grade(self, x, y, z, block, headroom=3, foundation="cobblestone"):
        self.footing(x, y-1, z, foundation)
        for h in range(y+1, y+headroom+1):
            if self.at(x, h, z) not in AIR:
                self.put(x, h, z, "air", only=SOFT)
        self.put(x, y, z, block)

    def door(self, x, y, z, facing, wood="spruce", hinge="left"):
        for i, half in enumerate(("lower", "upper")):
            self.put(x, y+i, z, state(wood+"_door", facing=facing, hinge=hinge, half=half))

    def normalize(self, block):
        key, _, fields = block.partition("[")
        if key not in self.defaults:
            raise ValueError(f"unknown block {key}")
        props = self.defaults[key].copy()
        for pair in filter(None, fields.rstrip("]").split(",")):
            k, v = pair.split("=")
            if k not in props:
                raise ValueError(f"unknown property {block}")
            props[k] = v
        return state(key, **props)

    def overlay(self, rows):
        for x, y, z, block in rows:
            if not isinstance(block, str) or not block or not all(type(n) is int for n in (x, y, z)):
                raise ValueError("expected integer x,y,z and a block state")
            self.put(x, y, z, self.normalize(block.removeprefix("minecraft:")))

    def finish(self):
        normalized = {}
        opposite = {"north": "south", "south": "north", "west": "east", "east": "west"}
        for (x, y, z), block in list(self.changes.items()):
            key = name(block)
            if key.endswith(("_fence", "glass_pane")) or key == "iron_bars":
                links = {"waterlogged": "waterlogged=true" in block}
                for face, (dx, dz) in DIRECTIONS.items():
                    other = self.at(x+dx, y, z+dz)
                    st = self.get(x+dx, y, z+dz)
                    links[face] = (other == key or
                        (other.endswith("_stairs") and "facing="+opposite[face] in st and "shape=outer" not in st) or
                        (other not in AIR | PLANTS | {"lantern", "water", "iron_chain", "soul_lantern", "melon", "pumpkin"}
                         and not other.endswith(("_stairs", "_slab", "_leaves", "_door", "_trapdoor", "_fence", "_torch"))))
                block = state(key, **links)
            if block not in normalized:
                normalized[block] = self.normalize(block)
            pos = (x, y, z)
            if normalized[block] == self.original(*pos):
                del self.changes[pos], self.owner[pos]
            else:
                self.changes[pos] = normalized[block]

    def export(self, output):
        self.finish()
        rows, reverse = [], []
        for pos, value in sorted(self.changes.items()):
            rows.append([*pos, value])
            reverse.append([*pos, self.original(*pos)])
        def counts(values):
            return dict(Counter(name(v) for v in values).most_common())
        report = {
            "dataVersion": self.version, "changed": len(rows),
            "columns": len({(x//16, z//16) for x, y, z in self.changes}),
            "phases": dict(Counter(self.owner.values())),
            "placed": counts(self.changes.values()), "removed": counts(r[3] for r in reverse),
            "bounds": [[fn(r[i] for r in rows) for i in range(3)] for fn in (min, max)],
        }
        path = Path(output)
        for suffix, doc in ((".json", {"changes": rows}), (".reverse.json", {"changes": reverse}),
                            (".report.json", report)):
            path.with_suffix(suffix).write_text(json.dumps(doc, indent=2 if doc is report else None,
                                               ensure_ascii=False), encoding="utf8")
        # Group by site, then build upwards. This is a placement reference,
        # not a recipe list (e.g. upper door halves do not cost another door).
        with path.with_suffix(".steps.csv").open("w", encoding="utf-8-sig", newline="") as f:
            writer = csv.writer(f)
            writer.writerow(("phase", "x", "y", "z", "before", "after"))
            def order(p):
                x, y, z = p
                return self.owner[p], y, z, x
            for pos in sorted(self.changes, key=order):
                writer.writerow((self.owner[pos], *pos, self.original(*pos), self.changes[pos]))
        return report

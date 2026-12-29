"""Open a read-only snapshot or a dense violet-volume grid with an optional plan."""
from contextlib import contextmanager
import json
from math import prod
import mmap
from pathlib import Path
from struct import Struct

if __package__:
    from .siteplan import Site
else:
    from siteplan import Site


class VolumeSite(Site):
    """Only map block indices. Reuse Site's absolute coordinates and overlay checks."""

    def __init__(self, doc, cells):
        self.origin = doc["origin"]
        self.size = doc["size"]
        for v in [self.origin, self.size]:
            if not isinstance(v, list) or len(v) != 3 or any(type(n) is not int for n in v):
                raise ValueError("expected integer XYZ origin and size")
        self.index = Struct({"u16le": "<H", "u8": "B"}[doc.get("format", "u16le")])
        if min(self.size) < 1 or prod(self.size) * self.index.size != len(cells):
            raise ValueError("volume size disagrees with blocks.bin")
        self.cells = cells
        self.entities = set()
        for sign in doc.get("signs", []):
            x, y, z = sign["pos"]
            self.entities.add((x + self.origin[0], y + self.origin[1], z + self.origin[2]))
        self._init_brushes()
        palette = doc["palette"]
        if not palette or not all(isinstance(s, str) for s in palette):
            raise ValueError("expected nonempty string palette")
        self.palette = [self.normalize(s.removeprefix("minecraft:")) for s in palette]
        if self.palette[0] != "air":
            raise ValueError("volume palette entry zero must be air")

    def original(self, x, y, z):
        sx, sy, sz = self.size
        i, j, k = x - self.origin[0], y - self.origin[1], z - self.origin[2]
        if not (0 <= i < sx and 0 <= j < sy and 0 <= k < sz):
            raise ValueError(f"outside selection {(x, y, z)}")
        offset = self.index.size * (i + sx * (k + sz * j))
        idx, = self.index.unpack_from(self.cells, offset)
        if idx >= len(self.palette):
            raise ValueError(f"unknown palette index {idx} at {(x, y, z)}")
        return self.palette[idx]


@contextmanager
def inspection(directory, plan=None):
    directory = Path(directory)
    changes = json.loads(Path(plan).read_bytes())["changes"] if plan else []
    if (directory / "scene.json").is_file():
        site = Site(directory)
        site.overlay(changes)
        yield site
    else:
        doc = json.loads((directory / "world.json").read_bytes())
        with (directory / "blocks.bin").open("rb") as f:
            with mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as cells:
                site = VolumeSite(doc, cells)
                site.overlay(changes)
                yield site

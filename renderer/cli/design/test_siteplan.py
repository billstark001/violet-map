"""Snapshot and exported-diff round trip, without client assets."""
from array import array
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

if __package__:
    from .siteplan import Site
    from .verify import verify
else:
    from siteplan import Site
    from verify import verify


class PlanTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        doc = {
            "origin": [-2, 64, 3], "size": [4, 2, 3], "worldDataVersion": 5023,
            "palette": [{"name": "minecraft:air"}, {"name": "minecraft:stone"}],
            "blockEntities": [{"position": [0, 64, 4]}],
        }
        (self.root / "scene.json").write_text(json.dumps(doc), encoding="utf8")
        (self.root / "cells.bin").write_bytes(bytes(4 * 4 * 2 * 3))
        self.site = Site(self.root)

    def test_defaults_are_independent_of_render_columns(self):
        self.assertEqual(self.site.defaults["stone"], {})
        self.assertEqual(self.site.defaults["crimson_stairs"], {
            "facing": "north", "half": "bottom", "shape": "straight", "waterlogged": "false",
        })

    def test_reserves_entities_and_out_of_grid(self):
        self.site.protect("station", (-2, 64, 3), (-1, 65, 4))
        for x in (-3, -2, -1, 0, 2):
            with self.assertRaises(ValueError):
                self.site.put(x, 64, 4, "stone")
        self.assertFalse(self.site.changes)

    def test_compare_by_state_and_detect_unplanned_changes(self):
        built = Site(self.root)
        built.palette.reverse()
        built.cells[::2] = array("H", [1] * 24)
        built.cells[2 * (3 + 4 * (2 + 3))] = 0
        plan = [(1, 65, 5, "minecraft:stone")]
        self.assertTrue(verify(self.site, built, plan)["equal"])
        built.cells[0] = 0
        report = verify(Site(self.root), built, plan)
        self.assertEqual(report["mismatches"], 1)
        self.assertEqual(report["examples"][0]["at"], [-2, 64, 3])

    def test_export_gets_final_state_only(self):
        self.site.overlay([(-2, 64, 3, "oak_log"), (-2, 64, 3, "air"), (0, 65, 4, "spruce_fence")])
        self.site.put(-1, 65, 4, "stone")
        self.site.export(self.root / "design.json")
        edits = json.loads((self.root / "design.json").read_bytes())["changes"]
        self.assertEqual(len(edits), 2)
        self.assertIn("west=true", edits[-1][3])
        reverse = json.loads((self.root / "design.reverse.json").read_bytes())["changes"]
        self.site.overlay(reverse)
        self.assertFalse(self.site.changes)


if __name__ == "__main__":
    unittest.main()

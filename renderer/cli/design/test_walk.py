"""Run with python -m unittest discover -s renderer/cli/design -p test_walk.py."""
from array import array
from contextlib import redirect_stdout
from io import StringIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

if __package__:
    from . import walk
else:
    import walk


class WalkingTests(unittest.TestCase):
    def corridor(self, floor, width=1):
        site = walk.Site.__new__(walk.Site)
        site.origin = (0, 0, 0)
        site.size = (len(floor), 7, width)
        site.palette = ["air"]
        site.cells = array("H", [0]) * (len(floor) * 7 * width * 2)
        site.changes = {}
        for x, material in enumerate(floor):
            for z in range(width):
                site.changes[x, 0, z] = material
        return site

    def test_shortest_cardinal_detour_and_shared_waypoints(self):
        site = self.corridor(["stone"] * 5, 3)
        site.changes[2, 1, 1] = "cobblestone_wall"
        report = walk.Walk(site).check([(0, 1, 1), (4, 1, 1), (4, 1, 0)], include_path=True)
        self.assertTrue(report["reachable"])
        first, second = report["segments"]
        self.assertEqual((first["steps"], second["steps"]), (6, 1))
        self.assertEqual(len(first["path"]), 7)
        self.assertNotIn([2, 1, 1], first["path"])
        self.assertEqual(first["path"][-1], second["path"][0])

    def test_unwalkable_floor_and_disconnected_diagnostics(self):
        for forbidden in ("air", "lava", "water[level=0]", "fire", "powder_snow", "magma_block",
                          "campfire", "cactus", "oak_fence", "cobblestone_wall", "glass_pane",
                          "iron_bars", "oak_slab[type=bottom,waterlogged=true]"):
            with self.subTest(forbidden):
                site = self.corridor(["stone", forbidden, "stone"])
                leg = walk.Walk(site).check([(0, 1, 0), (2, 1, 0)])["segments"][0]
                self.assertFalse(leg["reachable"])
                self.assertEqual(leg["reason"], "disconnected")
                self.assertEqual(leg["nearestReachable"], [0, 1, 0])
                self.assertEqual(leg["surroundings"]["east"]["below"], forbidden)

    def test_doors_and_two_blocks_of_clearance(self):
        for material, expected in (("oak_door[open=false]", True), ("copper_door", True),
                                   ("iron_door[open=false]", False), ("iron_door[open=true]", True),
                                   ("oak_fence_gate[open=false]", False), ("oak_fence", False),
                                   ("water", False), ("torch", True), ("stone", False)):
            with self.subTest(material):
                site = self.corridor(["stone"] * 3)
                for y in (1, 2):
                    site.changes[1, y, 0] = material
                result = walk.Walk(site).check([(0, 1, 0), (2, 1, 0)])
                self.assertEqual(result["reachable"], expected)
        site.changes[1, 1, 0] = "air"
        self.assertFalse(walk.Walk(site).check([(0, 1, 0), (2, 1, 0)])["reachable"])

    def test_half_slabs_top_slabs_stairs_and_headroom_for_jump(self):
        site = self.corridor(["stone", "oak_slab[type=bottom]", "oak_slab[type=top]", "stone", "stone"])
        site.changes[3, 1, 0] = "oak_stairs[half=bottom,facing=east]"
        site.changes[4, 1, 0] = "stone"
        route = [(0, 1, 0), (4, 2, 0)]
        leg = walk.Walk(site).check(route, include_path=True)["segments"][0]
        self.assertEqual([p[1] for p in leg["path"]], [1, 0.5, 1, 2, 2])
        self.assertTrue(walk.Walk(site).check([(1, 0.5, 0), (1, 0, 0)])["reachable"])
        site.changes[2, 3, 0] = "stone"
        self.assertFalse(walk.Walk(site).check(route)["reachable"])
        self.assertFalse(walk.Walk(site).check(route[::-1])["reachable"])

    def test_jump_limit_height_bounds_and_missing_endpoint(self):
        site = self.corridor(["stone"] * 3)
        site.changes[1, 1, 0] = "stone"
        route = [(0, 1, 0), (2, 1, 0)]
        self.assertTrue(walk.Walk(site).check(route)["reachable"])
        self.assertFalse(walk.Walk(site, max_y=1).check(route)["reachable"])
        site.changes[1, 2, 0] = "stone"
        self.assertFalse(walk.Walk(site).check(route)["reachable"])
        report = walk.Walk(site).check([(1, 1, 0), (2, 1, 0)])
        self.assertEqual(report["segments"][0]["reason"], "no_safe_endpoint")
        self.assertEqual(report["points"][0]["atRequest"]["feet"], "stone")
        shifted = walk.Walk(site).check([(0, 1, 0), (1, 1, 0)], radius=1)
        self.assertTrue(shifted["reachable"])
        self.assertEqual(shifted["points"][1]["actual"], [0, 1, 0])
        self.assertEqual(shifted["segments"][0]["steps"], 0)
        self.assertIsNone(walk.Walk(site).nearby((-1, 1, -1), 1))

    def test_cli_overlay_is_read_only_and_supports_negative_coordinates(self):
        with TemporaryDirectory() as directory:
            path = Path(directory)
            snapshot = {
                "origin": [-1, 0, 0], "size": [3, 4, 1], "worldDataVersion": 5023,
                "palette": [{"name": "minecraft:air"}, {"name": "minecraft:stone"}],
                "blockEntities": [],
            }
            (path / "scene.json").write_text(json.dumps(snapshot))
            data = b"".join(i.to_bytes(4, "little") for i in [1, 0, 1] + [0] * 9)
            (path / "cells.bin").write_bytes(data)
            plan = path / "plan.json"
            plan.write_text(json.dumps({"changes": [[0, 0, 0, "minecraft:stone"]]}))
            args = [directory, "--point", "-1,1,0", "--point", "1,1,0"]
            with redirect_stdout(StringIO()):
                self.assertEqual(walk.main(args), 1)
            output = StringIO()
            with redirect_stdout(output):
                self.assertEqual(walk.main(args + ["--plan", str(plan)]), 0)
            self.assertEqual(json.loads(output.getvalue())["segments"][0]["steps"], 2)
            self.assertEqual((path / "cells.bin").read_bytes(), data)


if __name__ == "__main__":
    unittest.main()

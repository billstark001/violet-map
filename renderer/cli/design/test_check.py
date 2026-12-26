"""Run python -B -m unittest discover -s renderer/cli/design -p test_check.py."""
from array import array
import unittest

if __package__:
    from .check import Site, check
else:
    from check import Site, check


class SupportTests(unittest.TestCase):
    def setUp(self):
        self.site = Site.__new__(Site)
        self.site.origin = (0, 0, 0)
        self.site.size = (7, 7, 7)
        self.site.palette = ["air"]
        self.site.cells = array("H", [0]) * (2 * 7**3)
        self.site.changes = {}
        self.site.defaults = {}

    def original(self, x, y, z, state):
        self.site.palette.append(state)
        self.site.cells[2 * (x + 7 * (z + 7 * y))] = len(self.site.palette) - 1

    def codes(self, changes):
        self.site.changes = changes
        return check(self.site)["counts"]

    def test_detached_groups_only_connect_across_faces(self):
        self.original(1, 1, 1, "stone")
        self.site.changes = {(2, 2, 1): "stone", (2, 3, 1): "stone"}
        self.assertEqual(check(self.site, connected=True)["counts"], {"detached_group": 1})
        self.site.changes[2, 1, 1] = "spruce_planks"
        self.assertEqual(check(self.site, connected=True)["counts"], {})

    def test_lantern_center_support(self):
        for block, valid in [("spruce_slab[type=top]", False), ("spruce_slab[type=bottom]", True),
                             ("iron_chain[axis=x]", False), ("iron_chain[axis=y]", True),
                             ("spruce_stairs[half=top]", False), ("spruce_stairs[half=bottom]", True)]:
            with self.subTest(block=block):
                codes = self.codes({(3, 2, 3): "lantern[hanging=true]", (3, 3, 3): block})
                self.assertEqual(codes, {} if valid else {"lantern_support": 1})
        self.assertEqual(self.codes({(3, 2, 3): "lantern", (3, 1, 3): "birch_fence"}), {})
        self.assertEqual(self.codes({(3, 2, 3): "lantern", (3, 1, 3): "brick_stairs[half=bottom]"}),
                         {"lantern_support": 1})

    def test_unaffected_original_failures_are_ignored(self):
        self.original(3, 1, 3, "stone")
        self.original(3, 2, 3, "gravel")
        self.original(3, 1, 2, "white_carpet")
        self.assertEqual(self.codes({(3, 1, 3): "air"}), {"gravity": 1})

    def test_carpet_and_plant_bedding(self):
        self.assertEqual(self.codes({(3, 2, 3): "red_carpet", (3, 2, 4): "poppy"}),
                         {"carpet_support": 1, "plant_soil": 1})
        self.assertEqual(self.codes({(3, 2, 3): "red_carpet", (3, 2, 4): "poppy",
                                     (3, 1, 3): "stone", (3, 1, 4): "grass_block"}), {})

    def test_door_pairs_and_floor(self):
        self.site.defaults["oak_door"] = {"half": "lower", "facing": "north", "hinge": "left"}
        changes = {(3, 2, 3): "oak_door"}
        self.assertEqual(self.codes(changes), {"door_halves": 1, "door_floor": 1})
        changes.update({(3, 1, 3): "stone", (3, 3, 3): "oak_door[half=upper,facing=east]"})
        self.assertEqual(self.codes(changes), {"door_halves": 1})
        changes.update({(3, 3, 3): "oak_door[half=upper]", (4, 1, 3): "stone", (4, 2, 3): "oak_door",
                        (4, 3, 3): "oak_door[half=upper]"})
        self.assertEqual(self.codes(changes), {"paired_door_hinges": 1})
        changes.update({(4, 2, 3): "oak_door[hinge=right]", (4, 3, 3): "oak_door[half=upper,hinge=right]"})
        self.assertEqual(self.codes(changes), {})

    def test_ladder_backing(self):
        self.assertEqual(self.codes({(3, 2, 3): "ladder[facing=west]", (2, 2, 3): "stone"}),
                         {"wall_backing": 1})
        self.assertEqual(self.codes({(3, 2, 3): "ladder[facing=west]", (4, 2, 3): "stone"}), {})

    def test_original_connection_must_be_reciprocal(self):
        self.original(3, 2, 3, "spruce_fence[east=false]")
        self.assertEqual(self.codes({(4, 2, 3): "oak_fence[west=true]"}), {"connection_pair": 1})
        self.assertEqual(self.codes({(4, 2, 3): "nether_brick_fence[west=false]"}), {})
        self.assertEqual(self.codes({(3, 2, 4): "brick_wall[east=low]", (4, 2, 4): "stone_brick_wall[west=tall]"}), {})
        self.assertEqual(self.codes({(3, 2, 4): "brick_wall[east=low]"}), {"dangling_connection": 1})

    def test_existing_water_newly_unsealed_and_sample_limit(self):
        self.original(3, 2, 3, "water[level=0]")
        self.original(4, 2, 3, "stone")
        self.original(3, 1, 3, "stone")
        self.assertEqual(self.codes({(4, 2, 3): "air", (3, 1, 3): "air"}), {"fluid_outlet": 2})
        report = check(self.site, limit=1)
        self.assertEqual((report["errors"], report["warnings"], report["omitted"]), (0, 2, 1))
        self.assertEqual(self.codes({(4, 2, 3): "stone_bricks"}), {})
        self.assertEqual(len(check(self.site, limit=0)["issues"]), 0)

    def test_fence_against_a_stair_uses_its_back_face(self):
        changes = {(2, 2, 2): "oak_fence[east=false]", (3, 2, 2): "oak_stairs[facing=west]"}
        self.assertEqual(self.codes(changes), {"connection_face": 1})
        changes[3, 2, 2] = "oak_stairs[facing=east]"
        self.assertEqual(self.codes(changes), {})
        changes[3, 2, 2] = "stone"
        changes[2, 2, 2] = "oak_fence[east=true]"
        self.assertEqual(self.codes(changes), {})


if __name__ == "__main__":
    unittest.main()

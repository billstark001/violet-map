import unittest

if __package__:
    from .corridor import inspect, strip
else:
    from corridor import inspect, strip


class Terrain:
    origin = (-5, -1, -5)
    size = (11, 10, 11)

    def __init__(self):
        self.blocks = {}

    def get(self, x, y, z):
        return self.blocks.get((x, y, z), "stone" if y == 0 else "air")


class Sections(unittest.TestCase):
    def test_hidden_obstruction_and_raised_deck(self):
        site = Terrain()
        site.blocks[0, 3, 1] = "oak_planks"
        line = [(-3, 1, 0), (3, 1, 0)]
        self.assertEqual(inspect(site, line, height=3)["failures"], 0)
        out = inspect(site, line, width=3, height=3, layers=True)
        self.assertEqual(out["failures"], 1)
        row, = [r for r in out["samples"] if r["problem"]]
        self.assertEqual(row["problem"], "obstruction")
        self.assertEqual(row["surface"]["ceiling"], "oak_planks")
        self.assertEqual([s["foot"] for s in row["layers"]], [4, 1])
        self.assertEqual((row["station"], row["offset"]), (3, 1))

    def test_slope_and_missing_floor(self):
        site = Terrain()
        site.blocks[0, 1, 0] = "oak_slab"
        site.blocks[1, 1, 0] = "stone"
        line = [(-1, 1, 0), (1, 2, 0)]
        self.assertEqual(inspect(site, line, tolerance=0)["failures"], 0)
        site.blocks[0, 1, 0] = "water"
        self.assertEqual(inspect(site, line)["samples"][1]["problem"], "grade")

    def test_diagonal_and_reverse(self):
        for b in [(3, 4, 1), (-1, 1, -5), (-4, 1, 4)]:
            a = (0, 1, 0)
            def cells(i, j):
                return {(x, z, round(y, 3)) for s, d, x, y, z in strip(i, j, 3)}
            self.assertEqual(cells(a, b), cells(b, a))

    def test_flat_endpoints_on_steep_grade(self):
        site = Terrain()
        for x in range(-2, 3):
            for z in range(-2, 3):
                site.blocks[x, 2 + x, z] = "stone"
        line = [(-1, 2, 0), (0, 3, 0), (1, 4, 0)]
        self.assertNotEqual(inspect(site, line, width=3)["failures"], 0)
        self.assertEqual(inspect(site, line, width=3, flat=True)["failures"], 0)

    def test_two_visits(self):
        site = Terrain()
        site.blocks[0, 4, 0] = "stone"
        out = inspect(site, [(-2, 1, 0), (2, 1, 0), (0, 5, 2), (0, 5, -2)])
        visits = [r["surface"]["foot"] for r in out["samples"] if not (r["x"] or r["z"])]
        self.assertEqual(visits, [1, 5])

    def test_outside_and_invalid(self):
        line = [(-6, 1, 0), (-5, 1, 0)]
        self.assertEqual(inspect(Terrain(), line)["samples"][0]["problem"], "outside")
        self.assertEqual(inspect(Terrain(), line, height=10)["failures"], 2)
        for kw in (dict(width=0), dict(height=-1), dict(tolerance=float("nan"))):
            with self.assertRaises(ValueError):
                inspect(Terrain(), line, **kw)
        with self.assertRaises(ValueError):
            inspect(Terrain(), [(0, 1, 2), (0, 2, 2)])

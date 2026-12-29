import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

if __package__:
    from .inspect_site import inspection
    from .corridor import inspect
else:
    from inspect_site import inspection
    from corridor import inspect


class DenseGrid(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.doc = dict(origin=[-5, -13, 42], size=[2, 4, 2],
                        palette=["minecraft:air", "stone", "oak_slab"])
        self.world = self.root / "world.json"
        self.data = self.root / "blocks.bin"

    def test_origin_little_endian_and_read_only_plan(self):
        for fmt, width in [("u8", 1), ("u16le", 2)]:
            self.world.write_text(json.dumps(dict(self.doc, format=fmt)))
            original = b"".join(i.to_bytes(width, "little") for i in [1, 1, 1, 2] + [0] * 12)
            self.data.write_bytes(original)
            with inspection(self.root) as v:
                self.assertIn("type=bottom", v.get(-4, -13, 43))
                with self.assertRaises(ValueError):
                    v.get(-6, -13, 43)
                self.assertEqual(inspect(v, [(-5, -12, 42), (-4, -12, 42)])["failures"], 0)
            plan = self.root / "plan.json"
            plan.write_text(json.dumps(dict(changes=[[-4, -11, 42, "stone"]])))
            with inspection(self.root, plan) as v:
                self.assertEqual(inspect(v, [(-5, -12, 42), (-4, -12, 42)])["failures"], 1)
            self.assertEqual(self.data.read_bytes(), original)

    def test_bad_index_and_dimensions(self):
        self.world.write_text(json.dumps(self.doc))
        for length in (32, 31, 33):
            self.data.write_bytes(bytes([255]) * length)
            with self.assertRaises(ValueError):
                with inspection(self.root) as v:
                    v.get(-5, -13, 42)

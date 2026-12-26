"""A 3 × 3 orchard for an empty 48 × 32 × 48 scene at origin (0, 0, 0)."""

load("lib/cloner.star", "clone", "grid", "radial_height")
load("lib/landscape.star", "tree")

def build():
    peak = param("peak", 9)
    if type(peak) != "int" or peak < 5 or peak > 14:
        fail("peak must be an integer from 5 to 14")
    layer("ground", "garden")
    box((0, 0, 0), (47, 2, 47), "dirt")
    box((0, 3, 0), (47, 3, 47), "grass_block")
    layer("trees", "garden/orchard")
    sites = grid((9, 9, 3), (3, 3), (14, 14))
    heights = radial_height((23, 23), 20, 5, peak)
    clone(tree, sites, {"kind": "oak"}, [heights])

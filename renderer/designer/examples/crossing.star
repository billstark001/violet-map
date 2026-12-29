"""A three-block path with a beam. Run on clear ground and check before export."""

load("@violet/ops.star", "assert_clearance", "assert_walkable", "assert_supported", "overlay", "state")

def build():
    x, y, z = param("center", [0, 0, 0])
    height = param("clearance", 3)
    layer("path")
    box((x - 4, y, z - 1), (x + 4, y, z + 1), "stone", only=AIR)
    layer("arch")
    for side in [-2, 2]:
        box((x, y, z + side), (x, y + height, z + side), "oak_log", only=AIR)
    overlay([[x, y + height + 1, z + dz, state("oak_log", axis="z")] for dz in range(-2, 3)])

    start = (x - 4, y + 1, z)
    end = (x + 4, y + 1, z)
    assert_supported()
    assert_clearance([start, end], width=3, height=3, flat_ends=True)
    assert_walkable(start, end)

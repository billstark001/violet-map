"""Scatter building generators by footprint anchor (x, z, floor y).

Effectors transform (anchor, parameters) in order. Each clone gets a fresh
parameter dictionary. Coordinate-driven fields stay stable when sites reorder.
"""

def grid(origin, count, distance):
    """Return a row-major array of footings over an XZ rectangle."""
    x, z, y = origin
    columns, rows = count
    dx, dz = distance
    if columns < 1 or rows < 1:
        fail("grid needs positive counts")
    return [(x+i*dx, z+j*dz, y) for j in range(rows) for i in range(columns)]

def clone(generator, anchors, parameters=None, effectors=()):
    """Run one generator per anchor, allowing effectors to veto individual sites."""
    for index, point in enumerate(anchors):
        options = dict(parameters) if parameters != None else {}
        for effect in effectors:
            point, options = effect(point, options, index)
            if point == None:
                break
        if point != None:
            x, z, y = point
            generator(x, z, y, **options)

def alternate_height(point, options, index):
    """A checkerboard height field for irregular planting sites."""
    x, z, _ = point
    options["height"] += (x+z)%2
    return point, options

def radial_height(center, radius, low, high):
    """An integer falloff from high at the center to low outside the circle."""
    if radius <= 0:
        fail("radius must be positive")

    def sample(point, options, index):
        x, z, _ = point
        dx = x-center[0]
        dz = z-center[1]
        weight = max(0, radius*radius-dx*dx-dz*dz)
        options["height"] = low + (high-low)*weight//(radius*radius)
        return point, options

    return sample

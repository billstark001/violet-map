"""Reusable timber frames, roofs and market stalls. Building anchors are (x, z, floor y)."""

TIMBER = "dark_oak_log"
PALE = "calcite"
WOOD = "spruce_planks"
TRIM = "polished_blackstone_bricks"
PANE = "glass_pane"
GLOW = "pearlescent_froglight"
PURPLE = "amethyst_block"
STONE = "stone_bricks"
BLACK = "deepslate_tile"
GREEN = "waxed_oxidized_cut_copper"
RED = "brick"
TILES = {BLACK: "deepslate_tiles", GREEN: GREEN, RED: "bricks", "dark_oak": "dark_oak_planks",
         "spruce": WOOD, "cherry": "cherry_planks", "polished_blackstone_brick": TRIM}

def state(base, **properties):
    return base + "[" + ",".join([k + "=" + str(properties[k]).lower() for k in sorted(properties)]) + "]"

def stair(kind, face, half="bottom"):
    return kind + "_stairs[facing=" + face + ",half=" + half + "]"

def slab(kind, half="bottom"):
    return kind + "_slab[type=" + half + "]"

def beam(log, axis):
    return log + "[axis=" + axis + "]"

def hedge(kind="azalea"):
    return kind + "_leaves[persistent=true]"

def door(x, y, z, facing, wood="spruce", hinge="left"):
    for offset, half in enumerate(("lower", "upper")):
        put(x, y+offset, z, state(wood+"_door", facing=facing, hinge=hinge, half=half))

def post(x, lo, hi, z, mat=TIMBER, **kw):
    box((x, lo, z), (x, hi, z), mat, **kw)

def line(x, z, x2, z2, y, mat, **kw):
    box((x, y, z), (x2, y, z2), mat, **kw)

def border(x0, z0, x1, z1, y, mat):
    for z in (z0, z1):
        line(x0, z, x1, z, y, mat)
    for x in (x0, x1):
        line(x, z0, x, z1, y, mat)

def hang(x, y, z, length=0):
    for k in range(length):
        put(x, y-k, z, "iron_chain")
    put(x, y-length, z, state("lantern", hanging=True))

def finial(x, y, z):
    put(x, y, z, TRIM)
    put(x, y+1, z, "cut_copper")
    put(x, y+2, z, "dark_oak_fence")
    put(x, y+3, z, "lantern")

def hip(x, z, y, r, d, tile=BLACK, edge="polished_blackstone_brick"):
    """Wide temple eaves, four pitched faces and a capped ridge."""
    for i in range(min(r, d)+1):
        a, b = r-i, d-i
        h = y+i
        k = edge if i == 0 else tile
        # Short timber rafters join staggered courses on all four slopes.
        if i >= 1:
            for dx, dz in ((a, 0), (-a, 0), (0, b), (0, -b)):
                put(x+dx, h-1, z+dz, WOOD, only=AIR)
                if i == 1:
                    put(x+dx-(1 if dx > 0 else -1 if dx < 0 else 0), h-1,
                        z+dz-(1 if dz > 0 else -1 if dz < 0 else 0), WOOD, only=AIR)
        if min(a, b) == 0:
            line(x-a, z-b, x+a, z+b, h, TILES[tile])
            line(x-a, z-b, x+a, z+b, h+1, slab(edge))
            break
        for s in (-1, 1):
            line(x-a+1, z+s*b, x+a-1, z+s*b, h, stair(k, "north" if s == 1 else "south"))
            line(x+s*a, z-b+1, x+s*a, z+b-1, h, stair(k, "west" if s == 1 else "east"))
            for u in (-1, 1):
                put(x+s*a, h, z+u*b, TILES[edge])
                put(x+s*a, h+1, z+u*b, slab(edge))
        if i == 0:
            border(x-a+1, z-b+1, x+a-1, z+b-1, h, WOOD)
            for u in (-1, 1):
                for v in (-1, 1):
                    hang(x+u*(a-1), h-1, z+v*(b-1))

def gable(x, z, y, half, depth, tile=BLACK, along_x=False, trim="dark_oak", infill=PALE):
    """Gable across a half-width, with contrasting bargeboards on both ends."""
    def loc(a, b):
        return (x+b, z+a) if along_x else (x+a, z+b)
    for a in range(-half, half+1):
        t = half-abs(a)
        h = y+t
        face = ("south" if a < 0 else "north") if along_x else ("east" if a < 0 else "west")
        for i in range(-depth, depth+1):
            xx, zz = loc(a, i)
            k = trim if abs(i) == depth or t == 0 else tile
            put(xx, h, zz, stair(k, face) if a else TILES[trim])
            if not a:
                put(xx, h+1, zz, slab(trim))
            if t and abs(i) == depth-1:
                for yy in range(y, h):
                    mat = TIMBER if yy == y or not a else infill
                    if abs(a) == 1 and y < yy and yy < y+3:
                        mat = "light_blue_stained_glass"
                    put(xx, yy, zz, mat)
        if t == 0:
            for sign in (-1, 1):
                xx, zz = loc(a, sign*(depth-1))
                put(xx, y-1, zz, stair(trim, face, "top"))
    for side in (-1, 1):
        xx, zz = loc(0, depth*side)
        if half >= 4:
            put(xx, y+1, zz, TRIM)
            put(xx, y+2, zz, "lantern")

def pad(x, z, y, r, d, rim=STONE, deck=WOOD):
    for a in range(-r, r+1):
        for b in range(-d, d+1):
            grade(x+a, y, z+b, rim if abs(a) == r or abs(b) == d else deck, 5, STONE)

def cottage(group, label, x, z, y, w, d, front, tile, wall, floors, shop,
            temple=False, accent="red", porch_posts=()):
    """Post-and-beam shop. Local v grows away from the street."""
    if floors not in (1, 2) or min(w, d) < 3:
        fail("cottage supports 1-2 floors and half-sizes of three or more")
    layer(label + ".shell", group)
    cross = front in ("east", "west")
    sx = 1 if front in ("north", "west") else -1
    rx, rz = (d, w) if cross else (w, d)
    back = {"east": "west", "west": "east", "north": "south", "south": "north"}[front]
    def loc(u, v):
        return (x+v*sx, z+u) if cross else (x+u, z+v*sx)
    def block(u, h, v, k):
        a, b = loc(u, v)
        put(a, y+h, b, k)
    pad(x, z, y, rx, rz)
    for floor in range(floors):
        h = 5*floor
        if floor:
            line(x-rx+1, z-rz+1, x+rx-1, z+rz-1, y+h, WOOD)
        for side in (-1, 1):
            for longitudinal, n in ((False, w), (True, d)):
                for i in range(-n, n+1):
                    u, v = (side*w, i) if longitudinal else (i, side*d)
                    pillar = abs(i) == n or (abs(i) == 2 if not longitudinal else i == 0)
                    for j in range(1, 6):
                        k = PALE if floor else wall
                        if pillar:
                            k = TIMBER
                        elif j == 5:
                            k = beam(TIMBER, "z" if longitudinal != cross else "x")
                        elif j == 1 and not floor:
                            k = "polished_andesite"
                        elif j in (2, 3) and (abs(i) < n-1 or n == 3):
                            k = PANE if not floor else "light_blue_stained_glass_pane"
                        block(u, h+j, v, k)
        # Interior beam, lamps on both sides of the central aisle.
        for v in (0, -d+2, d-2):
            a, b = loc(-w+1, v)
            c, e = loc(w-1, v)
            line(a, b, c, e, y+h+5, beam("spruce_log", "z" if cross else "x"))
        for v in (-d+2, d-2):
            block(0, h+4, v, state("lantern", hanging=True))
        for u in range(-w+1, w):
            block(u, h+1, d-1, "bookshelf" if floor or shop == "bookshelf" else WOOD)
            if abs(u) == w-2:
                block(u, h+2, d-1, "lantern")
        for v in range(-d+2, d-1):
            block(w-1, h+1, v, stair("spruce", "east" if not cross else "south"))
            block(0, h+1, v, accent+"_carpet")
        if not floor:
            block(w-2, 1, d-2, shop)
            if w >= 4:
                for v in (-1, 0, 1):
                    block(w-2, 1, v, slab("dark_oak", "top"))
        else:
            block(1, h+1, d-2, "crafting_table")
            block(-1, h+1, d-2, "bookshelf")
    # Five risers, clear two blocks of headspace over every tread.
    if floors == 2:
        if d < 4:
            fail("two floors require a half-depth of at least four")
        for i in range(5):
            block(-w+1, 5, i-2, "air")
            for j in range(1, i+1):
                block(-w+1, j, i-2, "bookshelf" if shop == "bookshelf" else WOOD)
            block(-w+1, i+1, i-2, stair("spruce", back))
            block(-w+2, 6, i-2, "spruce_fence")
        block(-w+1, 6, 3, "air")
        block(-w+1, 7, 3, "air")
    dx, dz = loc(0, -d)
    door(dx, y+1, dz, front, "cherry" if wall == "cherry_planks" else "spruce")
    block(0, 3, -d, GLOW)
    # Awning with angled brackets, flower boxes and street-side lanterns.
    for u in range(-2, 3):
        block(u, 4, -d-1, stair("dark_oak", back))
    for side in (-1, 1):
        block(side*2, 3, -d-1, stair("dark_oak", back, "top"))
        block(side, 3, -d-1, state("lantern", hanging=True))
        for i in range(3, w):
            if i in porch_posts:
                continue
            block(i*side, 1, -d-1, slab("spruce", "top"))
            block(i*side, 2, -d-1, hedge("flowering_azalea"))
        for v in (-d, 0, d):
            block(side*(w+1), 5*floors, v, stair("dark_oak",
                  ("north" if side > 0 else "south") if cross else ("west" if side > 0 else "east"), "top"))
    h = y+5*floors+1
    layer(label + ".roof", group)
    if temple:
        hip(x, z, h, rx+2, rz+2, tile)
    else:
        gable(x, z, h, w+1, d+1, tile, cross, "dark_oak" if tile != RED else BLACK)
        # Side walls reach the first row of roof tiles.
        for v in range(-d, d+1):
            for u in (-w, w):
                block(u, h-y, v, WOOD)
    if shop in ("crafting_table", "stonecutter"):
        layer(label + ".chimney", group)
        a, b = loc(w-1, d-1)
        post(a, y+1, h+4, b, "bricks")
        put(a, h+5, b, "chiseled_stone_bricks")
        put(a, h+6, b, slab("stone_brick"))

def stall(x, z, y, colour, produce, west=False):
    s = -1 if west else 1
    pad(x, z, y, 2, 3, "polished_andesite", WOOD)
    for u in (-1, 1):
        for v in (-1, 1):
            post(x+2*u, y+1, y+3, z+2*v, "dark_oak_fence")
        for v in range(-3, 4):
            cloth = (colour if v%2 == 0 else "white")+"_wool"
            line(x+3*u, z+v, x+2*u, z+v, y+4, cloth)
            line(x+u, z+v, x, z+v, y+5, cloth)
        line(x-1, z+2*u, x+1, z+2*u, y+4, beam(TIMBER, "x"))
        hang(x+3*s, y+3, z+2*u)
        put(x-2*s, y+1, z+u, produce)
    for v in (-1, 0, 1):
        put(x+2*s, y+1, z+v, "spruce_planks")
        if v:
            put(x+2*s, y+2, z+v, produce)
        else:
            put(x+2*s, y+2, z, colour+"_carpet")
    put(x-s, y+1, z-2, "crafting_table")
    put(x-s, y+1, z+2, "hay_block")
    put(x-s, y+2, z+2, "lantern")

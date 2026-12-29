"""Station district. The input is a read-only, unmodified overworld snapshot."""

load("@violet/ops.star", "state")
load("lib/architecture.star",
     "TIMBER", "PALE", "PANE", "WOOD", "TRIM", "GLOW", "PURPLE", "STONE",
     "GREEN", "BLACK", "RED", "TILES", "beam", "border", "cottage", "finial",
     "gable", "hang", "hedge", "hip", "line", "pad", "post", "slab", "stair",
     "stall")
load("lib/streets.star", "street", "square")
load("lib/landscape.star", "bed", "field", "lamppost", "tree")
load("lib/cloner.star", "clone", "alternate_height")

def council():
    layer("hall.shell", "district/civic/hall")
    # Original front porch, twin stairs and the fitted ground floor stay intact.
    box((192, 71, 350), (196, 82, 350), "air", only=["scaffolding"])
    line(190, 344, 191, 355, 74, WOOD, only=AIR)
    line(192, 346, 197, 353, 74, WOOD, only=AIR)
    for z in (343, 356):
        for x in range(190, 198):
            for y in range(75, 79):
                mat = "spruce_log" if x in (193, 194) else WOOD
                if y in (76, 77) and x in (191, 192, 195, 196):
                    mat = PANE
                put(x, y, z, mat)
    for z in range(344, 356):
        for y in range(75, 79):
            mat = "spruce_log" if z in (348, 351) else WOOD
            if y in (76, 77) and z in (345, 346, 349, 350, 353, 354):
                mat = PANE
            put(198, y, z, mat)
    for z in (345, 354):
        put(192, 75, z, "spruce_fence")
        put(192, 74, z, "spruce_fence")
        for x in range(193, 198):
            put(x, 74, z, WOOD, only=AIR)
            put(x, 75, z, "spruce_fence", only=AIR)
        put(196, 74, 344 if z == 345 else 355, WOOD)
        put(197, 74, 344 if z == 345 else 355, WOOD)
    for z in (349, 350):
        put(191, 75, z, "air", only=["spruce_fence"])
        put(191, 78, z, beam("spruce_log", "z"))
    for z in (348, 351):
        post(191, 75, 78, z, "spruce_log")
    # Reading gallery overlooking a long council table.
    for z in range(347, 353):
        put(194, 75, z, "dark_oak_fence")
        put(194, 76, z, "spruce_pressure_plate")
        if z not in (349, 350):
            put(193, 75, z, stair("dark_oak", "west"))
            put(195, 75, z, stair("dark_oak", "east"))
    for z in (347, 352):
        put(197, 75, z, "bookshelf")
        put(197, 76, z, "lantern")
    # Deck and attic, retain the four tall uprights on the original west wall.
    line(189, 343, 198, 356, 79, WOOD, only=AIR)
    for z in (346, 353):
        hang(194, 78, z)
    for z in range(344, 356):
        for y in range(80, 84):
            for x in (189, 198):
                mat = "spruce_log" if z in (348, 351) else PALE
                if z in (345, 346, 349, 350, 353, 354) and y in (81, 82):
                    mat = "cyan_stained_glass"
                put(x, y, z, mat, only=AIR)
    for z in (343, 356):
        for x in range(189, 199):
            for y in range(80, 84):
                mat = "spruce_log" if x in (189, 193, 194, 198) else PALE
                if x in (191, 192, 195, 196) and y in (81, 82):
                    mat = PANE
                put(x, y, z, mat, only=AIR)
    post(197, 75, 83, 350, state("ladder", facing="west"))
    # East wall backing the ladder, accessible attic and roof lantern.
    post(198, 75, 83, 350, "spruce_log")
    for z in (345, 354):
        line(190, z, 197, z, 83, beam("spruce_log", "x"))
        hang(194, 82, z)
    for x in (188, 199):
        for z in (343, 348, 351, 356):
            put(x, 78, z, stair("dark_oak", "west" if x == 199 else "east", "top"), only=AIR)
            put(x, 79, z, slab("dark_oak", "top"), only=AIR)
    # Corbels carry the porch fascia down to the old gallery posts.
    for z in (343, 348, 351, 356):
        post(185, 76, 79, z, "spruce_log", only=AIR)
        put(184, 79, z, stair("dark_oak", "east", "top"))
    line(185, 343, 185, 356, 79, beam("spruce_log", "z"))

def council_roof(tile):
    # Tapered roof around a square lantern with a gilded needle.
    layer("hall.roof", "district/civic/hall")
    hip(194, 350, 84, 7, 9, tile)
    hip(187, 350, 80, 4, 9, BLACK)

def council_lantern():
    layer("hall.lantern", "district/civic/hall")
    line(192, 348, 196, 352, 89, TRIM)
    for y in range(90, 94):
        for i in (-1, 1):
            for j in (-1, 1):
                put(194+i*2, y, 350+j*2, TIMBER)
        for dx, dz in ((0, -2), (0, 2), (2, 0), (-2, 0)):
            for i in range(-1, 2):
                put(194+dx+(i if dz else 0), y, 350+dz+(i if dx else 0), GLOW if i == 0 else "yellow_stained_glass")
    hip(194, 350, 94, 4, 4, BLACK, GREEN)
    finial(194, 99, 350)
    layer("hall.details", "district/civic/hall")
    # Front crest above the porch.
    for z in (349, 350):
        put(184, 79, z, PURPLE)
        put(183, 79, z, GLOW)
    # Hanging signal and desk lights inside the first storey.
    for z in (347, 352):
        hang(196, 73, z, 0)
    # Fill the side of the stairwells without closing the two entrances.
    for z in (344, 355):
        put(195, 74, z, "air", only=[WOOD])
        for x in (196, 197):
            put(x, 75, z, "spruce_fence")
    for x in (196, 197):
        for z in (344, 355):
            put(x, 74, z, WOOD)

def lodge():
    layer("lodge.shell", "district/homes/lodge")
    # Each arm follows the axes of the original L-shaped beams. The existing
    # outdoor stair, second-floor door, shop entrance and barrels stay put.
    for x, z in [(183, 407), (183, 413), (183, 419), (189, 401), (189, 407), (189, 413),
                (189, 419), (195, 401), (195, 407), (195, 413), (195, 419)]:
        post(x, 69, 72, z, "oak_log", only=AIR)
    for z, x0, x1 in [(401, 189, 195), (407, 183, 189), (419, 183, 195)]:
        for x in range(x0+1, x1):
            for y in range(69, 72):
                material = "oak_planks"
                if y == 70 and (x-x0)%6 in (2, 3, 4):
                    material = PANE
                put(x, y, z, material, only=AIR)
        line(x0, z, x1, z, 72, beam("oak_log", "x"))
    for x, z0, z1 in [(183, 407, 419), (189, 401, 407), (195, 401, 419)]:
        for z in range(z0+1, z1):
            for y in range(69, 72):
                material = "oak_planks"
                if y == 70 and (z-z0)%6 in (2, 3, 4):
                    material = PANE
                put(x, y, z, material, only=AIR)
        line(x, z0, x, z1, 72, beam("oak_log", "z"))
    # Existing deck over the shop and smokehouse.
    for x in range(180, 183):
        put(x, 70, 419, "oak_fence")
    for z in range(414, 419):
        put(179, 70, z, "oak_fence")
    for z in (413, 419):
        post(179, 69, 72, z, "oak_log", only=AIR)
    line(179, 412, 183, 420, 72, slab("spruce", "top"), only=AIR)
    for z in (414, 418):
        put(180, 72, z, WOOD)
        hang(180, 71, z)
    line(193, 408, 194, 412, 68, WOOD, only=AIR)
    line(184, 408, 188, 412, 68, WOOD, only=AIR)

def lodge_roof(tile):
    # Three connected gables, the larger north-south ridge sits above both wings.
    layer("lodge.roof", "district/homes/lodge")
    gable(189, 410, 73, 4, 7, tile, True, BLACK, "oak_planks")
    gable(189, 416, 73, 4, 7, tile, True, BLACK, "oak_planks")
    gable(192, 410, 74, 4, 10, tile, False, BLACK, "oak_planks")
    for z in (410, 416):
        put(196, 74, z, TRIM)
    line(189, 402, 195, 418, 73, WOOD, only=AIR)

def lodge_details():
    layer("lodge.details", "district/homes/lodge")
    for x, z in ((187, 410), (187, 416), (192, 404), (192, 411), (192, 416)):
        line(x-3, z, x+3, z, 72, beam("oak_log", "x"), only=AIR)
        put(x, 72, z, beam("oak_log", "x"))
        hang(x, 71, z)
    # Side tables and shelves, clear landing and circulation between wings.
    for x, z in ((194, 402), (184, 408), (184, 418), (194, 418)):
        put(x, 69, z, "bookshelf")
        put(x, 70, z, "lantern")
    for z in (403, 405, 414, 415, 416):
        put(190, 69, z, stair("spruce", "west"))
    line(184, 411, 188, 411, 69, "red_carpet", only=AIR)
    line(185, 416, 193, 416, 69, "red_carpet", only=AIR)
    for z in (405, 411, 417):
        put(196, 69, z, slab("spruce", "top"))
        put(196, 70, z, hedge("flowering_azalea"))
    for x in (185, 187):
        put(x, 68, 407, "oak_log", only=AIR)
    # Roofed porch above the lower entrance.
    for x in (183, 189):
        post(x, 65, 67, 406, "oak_fence", only=AIR)
        put(x, 68, 406, "oak_log", only=AIR)
    for x in (184, 188):
        put(x, 67, 406, state("lantern", hanging=True), only=AIR)

def bridge():
    layer("bridge.gallery", "district/roads/bridge")
    for z in range(347, 362):
        for x in range(158, 165):
            put(x, 64, z, WOOD if 158 < x and x < 164 else beam(TIMBER, "z"))
        for x in (158, 164):
            if z in (347, 351, 356, 361):
                footing(x, 63, z, TIMBER)
                put(x, 65, z, TIMBER)
                if z in (351, 356):
                    post(x, 66, 69, z)
                else:
                    put(x, 66, z, "lantern")
            elif x == 158 or z > 351:
                put(x, 65, z, "spruce_fence")
    for x in (158, 164):
        line(x, 350, x, 357, 69, beam(TIMBER, "z"))
        for z in (352, 355):
            hang(x, 68, z)
    # Clear-span covered section and low seats by the water.
    gable(161, 354, 70, 4, 4, GREEN, False, BLACK, "stripped_spruce_log")
    for z in (353, 354):
        put(159, 65, z, stair("spruce", "west"))
        put(163, 65, z, stair("spruce", "east"))
    for z in (351, 357):
        line(158, z, 164, z, 69, beam(TIMBER, "x"))
        hang(161, 68, z)
    for x in range(158, 165):
        for z in (362, 363):
            grade(x, 426-z, z, stair("stone_brick", "north"))
    street(165, 349, 181, 64, True, [(166, 1), (169, 1), (173, 1), (176, 1), (180, 1)])
    for x, h in ((168, 65), (172, 66), (179, 68)):
        for z in (346, 352):
            grade(x, h, z, STONE)
            put(x, h+1, z, TRIM)
            put(x, h+2, z, "lantern")

CLOCK = (184, 455, 64)

def clocktower():
    """Four dials with black hour pips, gold hands and a walk-up gallery."""
    layer("clock.body", "district/civic/clock")
    x, z, y = CLOCK
    street(x, 443, 448, 63, steps=[(446, 1)])
    pad(x, z, y, 6, 6, TRIM, "polished_andesite")
    for a in (-6, 6):
        for b in (-6, 6):
            post(x+a, y+1, y+7, z+b, TRIM)
    for s in (-1, 1):
        for across in (True, False):
            for i in range(-5, 6):
                a, b = (x+i, z+s*6) if across else (x+s*6, z+i)
                for j in range(1, 8):
                    k = TRIM if j in (1, 7) or abs(i) == 2 else "stripped_dark_oak_log"
                    if abs(i) < 2 and j <= 4:
                        k = "air"
                    elif abs(i) in (3, 4) and j in (2, 3, 4, 5):
                        k = PURPLE if j == 2 else "purple_stained_glass_pane"
                    elif j == 5 and i == 0:
                        k = GLOW
                    elif j == 6:
                        k = "crimson_planks"
                    put(a, y+j, b, k)
                if abs(i) == 2:
                    aa, bb = (a, b+s) if across else (a+s, b)
                    grade(aa, y, bb, TRIM)
                    post(aa, y+1, y+6, bb, "polished_basalt")
                    put(aa, y+4, bb, GLOW)
                    put(aa, y+5, bb, PURPLE)
            for i in (-4, 4):
                a, b = (x+i, z+s*4) if across else (x+s*4, z+i)
                post(a, y+1, y+6, b)
                put(a, y+3, b, "ochre_froglight")
    # An outer skirt leaves the dial room unobstructed.
    for i in range(3):
        r = 8-i
        for side in (-1, 1):
            put(x+side*(r-1), y+7+i, z, TRIM, only=AIR)
            put(x, y+7+i, z+side*(r-1), TRIM, only=AIR)
            line(x-r+1, z+side*r, x+r-1, z+side*r, y+7+i, stair(BLACK, "north" if side == 1 else "south"))
            line(x+side*r, z-r+1, x+side*r, z+r-1, y+7+i, stair(BLACK, "west" if side == 1 else "east"))
            for t in (-1, 1):
                put(x+t*r, y+7+i, z+side*r, TRIM)
                if i == 0:
                    hang(x+t*r, y+6, z+side*r, 1)
    line(x-5, z-5, x+5, z+5, y+7, WOOD)
    for h in range(8, 19):
        border(x-5, z-5, x+5, z+5, y+h, TRIM if h in (8, 9, 17, 18) else "crimson_planks")
        for a in (-5, 5):
            for b in (-5, 5):
                put(x+a, y+h, z+b, TRIM if h%4 else PURPLE)
    for s in (-1, 1):
        for across in (True, False):
            for i in range(-4, 5):
                a, b = (x+i, z+s*5) if across else (x+s*5, z+i)
                for j in range(-4, 5):
                    u = i*s if across else -i*s
                    k = TRIM
                    if i*i+j*j <= 12:
                        k = "smooth_quartz" if (i+j)%2 else "ochre_froglight"
                        if abs(i)+abs(j) == 3 and not i*j:
                            k = TRIM
                        if (u, j) in ((0, 0), (-1, 1), (1, 1), (2, 1)):
                            k = "gold_block"
                    elif abs(i) == 3 and abs(j) == 3:
                        k = PURPLE
                    put(a, y+13+j, b, k)
    # An open light well around the stairs, reading ledges beneath the dials.
    for j in (3, 4):
        border(x-j, z-j, x+j, z+j, y+12, WOOD)
    for i in range(-3, 4):
        for a, b in ((i, -3), (3, i), (i, 3), (-3, i)):
            if (a, b) not in ((-2, 3), (-3, 2)):
                put(x+a, y+13, z+b, "spruce_fence")
    # A spiral of straight flights, each quarter turn has a flat landing.
    posts = [(-2, 2), (-2, -2), (2, -2), (2, 2), (-2, 2)]
    h = 0
    for turn, face in enumerate(("north", "east", "south", "west")):
        a, b = posts[turn]
        c, d = posts[turn+1]
        for i in range(1, 5):
            xx = x+a+(c-a)*i//4
            zz = z+b+(d-b)*i//4
            if i < 4:
                h += 1
            if h in (4, 5, 6, 7):
                put(xx, y+7, zz, "air")
            put(xx, y+h, zz, stair("dark_oak", face) if i < 4 else WOOD)
            put(xx, y+h-1, zz, WOOD)
    for a, b in ((-1, 1), (1, 1), (1, -1), (-1, -1)):
        post(x+a, y+1, y+17, z+b, TIMBER)
        for j in (3, 10, 15):
            put(x+a, y+j, z+b, GLOW)
    for a in (-4, 4):
        for b in (-4, 4):
            put(x+a, y+8, z+b, "bookshelf")
            put(x+a, y+9, z+b, "lantern")

def clock_roof(tile):
    x, z, y = CLOCK
    layer("clock.roof", "district/civic/clock")
    hip(x, z, y+18, 7, 7, tile)
    finial(x, y+26, z)

def lookout():
    """Open hill sanctuary, two eaves framing the existing station."""
    layer("pavilion", "district/civic")
    x, z, y = 29, 401, 74
    pad(x, z, y, 6, 6, STONE, "polished_andesite")
    for i in range(-6, 7):
        for s in (-1, 1):
            for a, b in ((i, s*6), (s*6, i)):
                if abs(i) > 1 or a != 6:
                    put(x+a, y+1, z+b, "dark_oak_fence")
                if abs(i) == 6:
                    put(x+a, y+1, z+b, TRIM)
                    put(x+a, y+2, z+b, "lantern")
            if i != 0:
                continue
            for j in (2, 3, 4):
                for a, b in ((-4, s*j), (s*(j-2), s*4)):
                    put(x+a, y+1, z+b, stair("spruce", "west" if a == -4 else "south" if b > 0 else "north"))
    for a in (-5, 5):
        for b in (-5, -2, 2, 5):
            for xx, zz in ((x+a, z+b), (x+b, z+a)):
                post(xx, y+1, y+6, zz, "crimson_stem")
                put(xx, y+1, zz, TRIM)
                put(xx, y+5, zz, PURPLE)
    border(x-5, z-5, x+5, z+5, y+6, "dark_oak_planks")
    hip(x, z, y+7, 7, 7, BLACK)
    for j in range(7, 14):
        border(x-3, z-3, x+3, z+3, y+j, TIMBER)
        if j >= 11:
            for a in (-3, 3):
                for b in (-2, -1, 0, 1, 2):
                    k = GLOW if not b else "orange_stained_glass"
                    put(x+a, y+j, z+b, k)
                    put(x+b, y+j, z+a, k)
    hip(x, z, y+14, 5, 5, "spruce")
    finial(x, y+20, z)
    for a, b in ((-4, -4), (4, -4), (-4, 4), (4, 4)):
        line(x+a, z-4, x+a, z+4, y+6, beam(TIMBER, "z"))
        hang(x+a, y+5, z+b, 1)
    for a in range(-3, 4):
        for b in range(-3, 4):
            if abs(a)+abs(b) == 3:
                put(x+a, y, z+b, PURPLE)
    line(x-1, z-1, x+1, z+1, y+1, TRIM)
    post(x, y+2, y+4, z, GLOW)
    put(x, y+5, z, TRIM)
    put(x, y+6, z, "iron_chain")
    line(x-4, z, x+4, z, y+7, beam(TIMBER, "x"))

def roads():
    layer("roads.avenue", "district/roads")
    street(139, 367, 161, 62, True, r=1)
    street(147, 383, 161, 62, True, r=1)
    square(161, 369, 62, 8, 5)
    street(161, 364, 482, 62, steps=[(392, 1), (454, 1), (463, 1)], r=3)
    layer("roads.inn", "district/roads")
    street(126, 398, 203, 63, True)
    street(181, 401, 408, 63, r=1)
    street(186, 401, 405, 63, r=1)
    street(202, 401, 441, 63, steps=[(426, 1), (430, 1)])
    street(122, 440, 204, 63, True, [(196, 1), (199, 1)])
    layer("roads.market", "district/roads")
    square(161, 440, 63, 11, 10)
    street(128, 398, 410, 63)
    street(120, 411, 130, 63, True)
    street(122, 411, 440, 63)
    street(142, 398, 440, 63)
    street(123, 421, 161, 63, True, r=1)
    layer("roads.loop", "district/roads")
    street(112, 482, 164, 62, True, [(113, 1), (115, 1), (117, 1)])
    street(66, 408, 77, 62, True)
    street(77, 409, 83, 62, True, r=1)
    street(81, 409, 482, 62, steps=[(430, 1), (438, -1)])
    street(79, 482, 88, 62, True)
    street(63, 444, 81, 62, True)
    layer("roads.terrace", "district/roads")
    street(36, 401, 45, 74, True, [(38, -1), (40, -1), (42, -1), (44, -1)])
    bridge()

def bookbindery(floors):
    cottage("district/shops/bookbindery", "bookbindery", 133, 430, 63, 5, 5, "east",
            GREEN, "stripped_birch_log", floors, "bookshelf", accent="cyan")

def shops():
    # Rows perpendicular to the avenue, interrupted by two small cross alleys.
    cottage("district/shops/paper", "paper", 135, 405, 63, 4, 3, "south",
            RED, PALE, 1, "crafting_table")
    cottage("district/shops/teahouse", "teahouse", 132, 459, 64, 7, 6, "north",
            "spruce", "cherry_planks", 2, "bookshelf", temple=True, accent="pink")
    cottage("district/shops/tiles", "tiles", 148, 470, 65, 5, 5, "east",
            RED, "terracotta", 1, "stonecutter")
    cottage("district/homes/inn", "inn", 69, 424, 63, 6, 5, "east",
            BLACK, "stripped_oak_log", 2, "crafting_table", accent="blue")
    cottage("district/shops/weaving", "weaving", 68, 459, 63, 5, 5, "north",
            GREEN, PALE, 1, "crafting_table", accent="cyan")
    layer("roads.shops", "district/roads")
    street(139, 430, 140, 63, True, r=1)
    street(132, 443, 452, 63, steps=[(449, 1)])
    street(154, 470, 157, 65, True, r=1)
    street(75, 424, 78, 63, True, [(78, -1)], r=1)
    street(68, 447, 453, 62, steps=[(452, 1)], r=1)
    street(135, 409, 421, 63, r=1)

def mill():
    cottage("district/river/mill", "mill", 216, 415, 63, 6, 5, "west",
            BLACK, "bricks", 2, "crafting_table", accent="brown")
    layer("mill.wheel", "district/river/mill")
    street(205, 415, 210, 63, True)
    # Static undershot wheel with paired rims, blades and an axle bearing.
    line(221, 415, 228, 415, 66, beam("stripped_oak_log", "x"))
    for x in (224, 227):
        for a in range(-4, 5):
            for b in range(-4, 5):
                k = a*a+b*b
                if 12 <= k and k <= 20:
                    put(x, 66+a, 415+b, TIMBER)
                if k < 12 and (a == b or a == -b or a*b == 0):
                    put(x, 66+a, 415+b, "stripped_spruce_log")
        put(x, 66, 415, "cut_copper")
    for a, b in ((4, 0), (0, 4), (0, -4), (-4, 0), (3, 3), (-3, -3), (3, -3), (-3, 3)):
        line(224, 415+b, 227, 415+b, 66+a, WOOD)
    for a in range(219, 231):
        for b in range(403, 407):
            put(a, 63, b, WOOD)
            if a in (219, 223, 226, 230) and b in (403, 406):
                footing(a, 62, b, TIMBER)
                put(a, 63, b, TIMBER)
                put(a, 64, b, "spruce_log")
                put(a, 65, b, "lantern")
    street(211, 405, 218, 63, True, r=1)
    street(207, 406, 415, 63, r=1)
    street(207, 405, 211, 63, True, r=1)
    line(210, 423, 218, 423, 63, "gravel")
    for x, z in ((213, 408), (217, 408), (219, 422), (215, 422)):
        put(x, 64, z, "hay_block", only=AIR + PLANTS)
    street(205, 440, 207, 65, True, [(207, 1)], r=1)
    layer("landscape.fields", "district/landscape")
    field(213, 439, 66)
    field(69, 474, 63)
    field(191, 430, 63)
    field(133, 474, 65)

def stalls(awning):
    layer("market.stalls", "district/market")
    for x, z, c, k in ((150, 405, "red", "melon"), (150, 414, "cyan", "pumpkin"),
                    (150, 426, "yellow", "hay_block"), (149, 455, "purple", "amethyst_block")):
        stall(x, z, 63, c if awning == "mixed" else awning, k)
    stall(174, 410, 63, "orange" if awning == "mixed" else awning, "honeycomb_block", True)
    stall(174, 420, 63, "green" if awning == "mixed" else awning, "hay_block", True)

def market():
    layer("market.paths", "district/market")
    street(153, 402, 157, 63, True, r=1)
    street(153, 413, 157, 63, True, r=1)
    street(153, 426, 157, 63, True, r=1)
    street(152, 455, 157, 63, True, [(156, 1)], r=1)
    for z in (410, 420):
        street(165, z, 171, 63, True, r=1)
    layer("market.fountain", "district/market")
    # The station's central star becomes a walk-around basin. No falling fluids.
    for a in range(-8, 9):
        for b in range(-8, 9):
            x, z = 161+a, 440+b
            t = abs(a)+abs(b)
            r = max(abs(a), abs(b))
            if t in (7, 8):
                put(x, 63, z, TRIM if t == 8 else PURPLE)
            if t == 8 and abs(a)%2 == 0:
                put(x, 63, z, GLOW)
            if r == 6 and min(abs(a), abs(b)) <= 1:
                put(x, 63, z, "crimson_planks")
            if r <= 4 and t <= 6:
                edge = r == 4 or t == 6
                put(x, 63, z, TRIM if edge else "prismarine_bricks")
                put(x, 64, z, "polished_blackstone" if edge else state("water", level=0))
                if edge:
                    put(x, 65, z, slab("polished_blackstone_brick"))
                    if t == 6 and abs(a) == 3:
                        put(x, 65, z, PURPLE)
                        put(x, 66, z, "lantern")
                elif t in (2, 4):
                    put(x, 63, z, "sea_lantern")
    post(161, 64, 69, 440, TRIM)
    for y in (66, 68, 70):
        put(161, y, 440, GLOW)
    for s in (-1, 1):
        for x, z in ((161+s, 440), (161, 440+s)):
            put(x, 64, z, TRIM)
            put(x, 65, z, "crimson_planks")
            put(x, 67, z, PURPLE)
            put(x, 68, z, slab("polished_blackstone_brick"))
    put(161, 71, 440, PURPLE)
    put(161, 72, 440, "lantern")

def back_yard():
    layer("lodge.kitchen", "district/homes/lodge")
    # Behind the original door and under the existing open lean-to.
    for x in range(180, 196):
        for z in range(420, 424):
            if at(x, 64, z) not in AIR + PLANTS or at(x, 63, z) not in SOFT:
                continue
            grade(x, 63, z, "polished_andesite" if z == 423 else "bricks", headroom=1)
    for x in (184, 185, 186, 187, 188, 191, 192, 193, 194):
        put(x, 64, 420, "crafting_table" if x in (184, 191) else WOOD)
        if x in (186, 193):
            put(x, 65, 420, "lantern")
    for x in (185, 186, 191, 192, 193):
        put(x, 64, 422, stair("spruce", "south"))
    street(178, 425, 184, 63, True, r=1)
    street(179, 425, 436, 63, r=1)

def gardens():
    layer("landscape.lights", "district/landscape")
    lamps = [(151, 365, 62), (169, 365, 62), (156, 376, 62), (166, 376, 62),
                  (156, 389, 62), (166, 389, 62), (156, 402, 63), (166, 402, 63),
                  (156, 418, 63), (166, 418, 63), (151, 431, 63), (171, 431, 63),
                  (151, 449, 63), (171, 449, 63), (156, 461, 64), (166, 461, 64),
                  (156, 478, 65), (166, 478, 65), (140, 478, 65), (121, 478, 65),
                  (77, 479, 63), (77, 464, 62), (77, 449, 62), (77, 432, 63), (77, 413, 62),
                  (177, 402, 63), (198, 395, 63), (199, 422, 63), (198, 436, 65),
                  (191, 444, 63), (211, 425, 63), (37, 405, 74), (37, 397, 74)]
    clone(lamppost, lamps)
    for x, z, y, n in [(146, 404, 63, 12), (146, 424, 63, 9), (177, 408, 63, 15),
                    (173, 432, 63, 6), (173, 444, 63, 5), (198, 402, 63, 14),
                    (76, 417, 63, 6), (76, 426, 63, 6), (76, 453, 62, 9), (76, 469, 63, 8),
                    (119, 424, 63, 13), (119, 453, 63, 10), (141, 466, 65, 9)]:
        bed(x, z, y, n)
    for x, z, y, n in [(126, 445, 63, 5), (134, 445, 63, 10), (175, 436, 63, 10),
                    (175, 444, 63, 6), (188, 444, 63, 4), (125, 415, 63, 7),
                    (148, 372, 62, 6), (167, 372, 62, 5), (206, 449, 65, 12)]:
        bed(x, z, y, n, True)
    # Benches on the diagonal corners leave the four axis streets clear.
    for s in (-1, 1):
        for u in (-1, 1):
            for i in range(-1, 2):
                put(161+s*8, 64, 440+u*6+i, stair("spruce", "east" if s > 0 else "west"))

def blossoms(height):
    layer("landscape.blossoms", "district/landscape")
    cherries = [(148, 359, 62), (172, 369, 62), (152, 392, 62), (174, 394, 63),
                  (127, 417, 63), (143, 450, 63), (171, 454, 64), (181, 429, 63), (176, 346, 68),
                  (207, 349, 65), (195, 442, 64), (209, 422, 63), (65, 437, 63), (71, 449, 62),
                  (40, 410, 72), (18, 396, 78), (167, 474, 65)]
    clone(tree, cherries, {"height": height}, [alternate_height])
    oaks = [(181, 370, 63), (119, 446, 63), (121, 466, 64), (144, 460, 64),
                  (67, 413, 62), (60, 462, 62), (190, 466, 63), (176, 467, 64), (218, 452, 65),
                  (139, 414, 62), (170, 403, 63), (172, 426, 63), (187, 359, 67)]
    clone(tree, oaks, {"kind": "oak", "height": 5})

def high_street():
    # The unfinished andesite kerb runs eight blocks beyond the old stair.
    layer("roads.west", "district/roads")
    for z in range(415, 424):
        for x in range(46, 52):
            if at(x, 70, z) == "polished_andesite":
                continue
            grade(x, 70, z, "polished_andesite" if x in (46, 51) else STONE)
    street(48, 424, 446, 70, steps=[(425, -1), (432, -1), (436, -1), (441, -1)])
    street(51, 444, 62, 66, True, [(52, -1), (56, -1), (59, -1), (62, -1)])
    lamps = ((45, 423, 70), (51, 423, 70), (45, 434, 68), (51, 434, 68),
                  (45, 446, 66), (57, 447, 64), (57, 441, 64))
    clone(lamppost, lamps)
    # Retain the long view of the original entry lamp. Elevation drops to y70.
    street(31, 356, 45, 73, True, [(34, -1), (39, -1), (43, -1)])
    street(31, 345, 361, 73)
    square(31, 350, 73, 7, 4)
    street(39, 348, 42, 73, True, r=1)
    street(42, 343, 349, 73, r=1)
    cottage("district/guild", "guild", 31, 339, 73, 8, 5, "south",
            BLACK, "cherry_planks", 2, "crafting_table", temple=True, accent="purple", porch_posts=(4, 7))
    layer("guild.porch", "district/guild")
    for x in (24, 27, 35, 38):
        post(x, 74, 78, 345)
        put(x, 79, 345, TRIM)
        put(x, 80, 345, "lantern")
    for a, b in ((24, 27), (35, 38)):
        for x in range(a+1, b):
            put(x, 74, 345, "spruce_fence")
    for x in (25, 37):
        for z in (347, 353):
            grade(x, 73, z, STONE)
            put(x, 74, z, "spruce_log")
            put(x, 75, z, "lantern")
    for x in (26, 36):
        for z in range(349, 352):
            put(x, 74, z, stair("spruce", "west" if x < 31 else "east"))
    layer("guild.stable", "district/guild")
    # Open stalls for horses. Three-block-wide, full-height exits to the yard.
    x, z, y = 32, 366, 72
    pad(x, z, y, 7, 4, STONE, "coarse_dirt")
    for a in range(-7, 8):
        put(x+a, y+1, z+4, WOOD)
        put(x+a, y+2, z+4, "spruce_fence")
    for i in (-7, -2, 2, 7):
        for b in (-4, 4):
            post(x+i, y+1, y+4, z+b)
        for b in range(-3, 4):
            put(x+i, y+1, z+b, "spruce_fence")
        line(x+i, z-4, x+i, z+4, y+4, beam("spruce_log", "z"))
    for b in (-4, 4):
        line(x-7, z+b, x+7, z+b, y+4, beam(TIMBER, "x"))
    gable(x, z, y+5, 5, 8, RED, True, BLACK)
    for i in (-5, 0, 5):
        put(x+i, y+1, z+3, "hay_block")
        put(x+i, y+1, z+2, "hay_block")
        line(x+i, z-4, x+i, z+4, y+5, beam("spruce_log", "z"))
        hang(x+i, y+4, z)
    street(25, 360, 39, 73, True, r=1)
    for i in range(25, 40):
        for j in (361, 362):
            if i in (25, 30, 34, 39) and j == 362:
                continue
            grade(i, 73 if j == 361 else 72, j, stair("stone_brick", "north") if j == 361 else STONE)
    bed(40, 361, 72, 8)
    layer("landscape.orchard", "district/landscape")
    tree(42, 332, 73, height=6)
    tree(40, 352, 72, height=6)
    tree(22, 349, 75, "oak", 6)
    tree(42, 426, 70, height=6)
    tree(54, 432, 67, "oak", 5)

def _roof(key, default):
    tile = param(key, default)
    if tile not in TILES:
        fail(key, "must be one of", sorted(TILES))
    return tile

def build():
    hall = _roof("hall_roof", GREEN)
    clock = _roof("clock_roof", GREEN)
    house = _roof("lodge_roof", RED)
    height = param("tree_height", 6)
    floors = param("shop_floors", 2)
    awning = param("market_colour", "mixed")
    if type(height) != "int" or height not in (5, 6, 7, 8):
        fail("tree_height must be an integer from 5 to 8")
    if type(floors) != "int" or floors not in (1, 2):
        fail("shop_floors must be 1 or 2")
    if awning not in ("mixed", "white", "orange", "magenta", "light_blue", "yellow",
                      "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue",
                      "brown", "green", "red", "black"):
        fail("unknown canopy colour", awning)
    protect("cherry house and footbridges", (110, 32, 300), (139, 191, 356))
    protect("north-south railway", (88, 65, 310), (110, 191, 500))
    protect("east-west railway", (-100, 75, 376), (287, 191, 388))
    protect("station", (54, 58, 369), (146, 191, 395))
    # Order also determines stacking at shared plots. Each varying argument
    # belongs to its own component so repainting the roof keeps its walls.
    component("hall", council, [])
    component("hall.roof", council_roof, [hall])
    component("hall.lantern", council_lantern, [])
    component("lodge", lodge, [])
    component("lodge.roof", lodge_roof, [house])
    component("lodge.details", lodge_details, [])
    component("roads", roads, [])
    component("bookbindery", bookbindery, [floors])
    component("shops", shops, [])
    component("clock", clocktower, [])
    component("clock.roof", clock_roof, [clock])
    component("pavilion", lookout, [])
    component("mill", mill, [])
    component("market.stalls", stalls, [awning])
    component("market", market, [])
    component("kitchen", back_yard, [])
    component("gardens", gardens, [])
    component("blossoms", blossoms, [height])
    component("west", high_street, [])

    # Renovation is limited to the two unfinished buildings. All other
    # replacements are restricted to terrain and the few overhanging leaves.
    validate_site((92, 383), 200, SOFT + ["spruce_leaves"], [
        ((183, 70, 342), (200, 191, 357)),
        ((178, 68, 400), (197, 191, 421)),
    ])

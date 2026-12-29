"""Lampposts, hedges, trees and irrigated 9 x 9 vegetable plots."""

load("@violet/ops.star", "state")
load("architecture.star", "GLOW", "STONE", "TRIM", "beam", "hedge", "line", "post", "slab")

def field(x, z, y):
    """Nine by nine beds with a single covered water source."""
    for a in range(-5, 6):
        for b in range(-5, 6):
            if abs(a) == 5 or abs(b) == 5:
                grade(x+a, y, z+b, beam("spruce_log", "x" if abs(b) == 5 else "z"))
            elif a == 0 and b == 0:
                grade(x, y, z, state("spruce_slab", type="top", waterlogged=True))
                put(x, y+1, z, "lantern")
            else:
                grade(x+a, y, z+b, state("farmland", moisture=7))
                put(x+a, y+1, z+b, state("carrots" if (a+5)%3 == 0 else "wheat", age=7))
    for i in (-5, 5):
        for j in (-5, 5):
            put(x+i, y+1, z+j, "spruce_fence")
            put(x+i, y+2, z+j, "lantern")

def lamppost(x, z, y):
    grade(x, y, z, STONE)
    put(x, y+1, z, TRIM)
    post(x, y+2, y+3, z, "dark_oak_fence")
    put(x, y+4, z, GLOW)
    put(x, y+5, z, slab("polished_blackstone_brick"))

def tree(x, z, y, kind="cherry", height=6):
    """Branch forks and layered crowns, using sheared leaves."""
    mat = kind+"_log"
    leaves = hedge(kind)
    grade(x, y, z, "grass_block")
    post(x, y+1, y+height, z, mat)
    spin = (x+z)%4
    ends = [(x, y+height+1, z)]
    for i, branch in enumerate(((1, 0), (0, -1), (-1, 0), (0, 1))):
        a, b = branch
        n = (i+spin)%4
        h = y+height-2+n%2
        t = 2 if n != 1 else 3
        line(x+a, z+b, x+t*a, z+t*b, h, beam(mat, "x" if a else "z"))
        put(x+t*a, h+1, z+t*b, mat)
        ends.append((x+t*a, h+1, z+t*b))
    for xx, h, zz in ends:
        for j in range(-1, 3):
            for a in range(-2, 3):
                for b in range(-2, 3):
                    edge = (xx*37+zz*19+a*7-b*11+j*13)%7
                    if a*a+b*b+(j*2-1)*(j*2-1)//2 > 6 or abs(a)+abs(b) >= 3 and edge < 3:
                        continue
                    if j < 0 and edge < 4:
                        continue
                    put(xx+a, h+j, zz+b, leaves, only=AIR)
    if kind == "cherry":
        for a in range(-3, 4):
            for b in range(-3, 4):
                h = surface(x+a, z+b, y+1)
                if (a*a+b*b)%4 == 1 and at(x+a, h, z+b) == "grass_block":
                    put(x+a, h+1, z+b, state("pink_petals", flower_amount=1+abs(a+b)%4), only=AIR + ["short_grass"])

def bed(x, z, y, count, across=False):
    for i in range(count):
        a, b = (x+i, z) if across else (x, z+i)
        grade(a, y, b, "grass_block")
        k = hedge("flowering_azalea") if i%3 == 1 else hedge()
        if i in (0, count-1):
            put(a, y+1, b, TRIM)
            put(a, y+2, b, "lantern")
        else:
            put(a, y+1, b, k)

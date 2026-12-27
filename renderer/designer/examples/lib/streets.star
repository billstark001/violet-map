"""Graded roads and plazas. Street steps refer to absolute x or z coordinates."""

load("architecture.star", "GLOW", "PURPLE", "STONE", "TRIM", "stair")

def street(x, z, end, y, across=False, steps=(), r=2):
    """Stone-brick paving continuous with the west stair. Steps change by one."""
    start = x if across else z
    for n in range(min(start, end), max(start, end)+1):
        h = y
        delta = 0
        for position, change in steps:
            if position <= n:
                h += change
            if position == n:
                delta = change
        for w in range(-r, r+1):
            a, b = (n, z+w) if across else (x+w, n)
            k = "polished_andesite" if abs(w) == r else STONE
            if delta:
                direction = ("east" if across else "south") if delta > 0 else ("west" if across else "north")
                k = stair("stone_brick", direction)
            elif n%8 == 0:
                k = GLOW if abs(w) == r else "cracked_stone_bricks" if w == 0 else STONE
            elif w == 0 and r >= 3 and n%8 in (3, 4, 5):
                k = TRIM if n%8 != 4 else PURPLE
            if at(a, h, b) in (STONE, "polished_andesite") and not changed(a, h, b):
                continue
            grade(a, h+1 if delta < 0 else h, b, k, headroom=4)

def square(x, z, y, r, d):
    for a in range(-r, r+1):
        for b in range(-d, d+1):
            edge = min(r-abs(a), d-abs(b))
            if abs(a)+abs(b) > r+d-3:
                continue
            k = STONE
            if edge == 0:
                k = "polished_andesite"
            if (abs(a)+abs(b))%8 == 4:
                k = "polished_tuff"
            if edge == 1:
                k = TRIM if (a+b)%6 else GLOW
            grade(x+a, y, z+b, k)

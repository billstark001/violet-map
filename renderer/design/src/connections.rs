//! Local support and attachment rules for both projection and static inspection.
//! These approximate exposed faces, not placement order or neighbor updates.
use crate::{
    Point,
    materials::{AIR, PLANTS},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    North,
    South,
    East,
    West,
    Up,
    Down,
}

impl Face {
    /// This order also determines the order of diagnostic samples.
    pub const SIDES: [Self; 4] = [Self::North, Self::South, Self::East, Self::West];
    pub const ALL: [Self; 6] = [
        Self::North,
        Self::South,
        Self::East,
        Self::West,
        Self::Up,
        Self::Down,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::North => "north",
            Self::South => "south",
            Self::East => "east",
            Self::West => "west",
            Self::Up => "up",
            Self::Down => "down",
        }
    }
    pub fn opposite(self) -> Self {
        match self {
            Self::North => Self::South,
            Self::South => Self::North,
            Self::East => Self::West,
            Self::West => Self::East,
            Self::Up => Self::Down,
            Self::Down => Self::Up,
        }
    }
    pub fn offset(self) -> Point {
        match self {
            Self::North => [0, 0, -1],
            Self::South => [0, 0, 1],
            Self::East => [1, 0, 0],
            Self::West => [-1, 0, 0],
            Self::Up => [0, 1, 0],
            Self::Down => [0, -1, 0],
        }
    }
    pub fn step(self, p: Point) -> Option<Point> {
        let [dx, dy, dz] = self.offset();
        Some([
            p[0].checked_add(dx)?,
            p[1].checked_add(dy)?,
            p[2].checked_add(dz)?,
        ])
    }
    pub fn horizontal(name: &str) -> Option<Self> {
        Self::SIDES.into_iter().find(|face| face.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Wall,
    Wood,
    Nether,
    Pane,
}

impl Family {
    pub fn of(kind: &str) -> Option<Self> {
        let kind = kind.strip_prefix("minecraft:").unwrap_or(kind);
        if kind.contains(':') {
            return None;
        }
        if kind.ends_with("_wall") {
            Some(Self::Wall)
        } else if kind == "nether_brick_fence" {
            Some(Self::Nether)
        } else if kind.ends_with("_fence") {
            Some(Self::Wood)
        } else if kind.ends_with("glass_pane") || kind.ends_with("_bars") {
            Some(Self::Pane)
        } else {
            None
        }
    }

    /// The neighbor lies on `side` of the connector, exposing its opposite face.
    pub fn connects(self, side: Face, neighbor: Block<'_>) -> bool {
        if neighbor.custom() {
            return false;
        }
        let kind = neighbor.kind;
        if let Some(other) = Self::of(kind) {
            return self == other
                || matches!(
                    (self, other),
                    (Self::Pane, Self::Wall) | (Self::Wall, Self::Pane)
                );
        }
        let back = side.opposite();
        if kind.ends_with("_fence_gate") {
            let facing = neighbor.property("facing").unwrap_or("north");
            return self != Self::Pane && facing != side.name() && facing != back.name();
        }
        neighbor.supports(back, false)
            && !kind.ends_with("_leaves")
            && !matches!(
                kind,
                "barrier"
                    | "carved_pumpkin"
                    | "jack_o_lantern"
                    | "melon"
                    | "pumpkin"
                    | "shulker_box"
            )
    }

    /// Resolve the presence of an edge. Retain a wall's authored height if it connects.
    pub fn edge(self, connected: bool, existing: Option<&str>) -> &'static str {
        match (self, connected) {
            (Self::Wall, false) => "none",
            (Self::Wall, true) if existing == Some("tall") => "tall",
            (Self::Wall, true) => "low",
            (_, true) => "true",
            (_, false) => "false",
        }
    }
}

/// Borrow a block state without allocating or discarding the original report text.
#[derive(Clone, Copy, Debug)]
pub struct Block<'a> {
    pub text: &'a str,
    pub kind: &'a str,
    properties: &'a str,
}
impl<'a> Block<'a> {
    pub fn new(text: &'a str) -> Self {
        let (kind, properties) = text.split_once('[').unwrap_or((text, ""));
        Self {
            text,
            kind: kind.strip_prefix("minecraft:").unwrap_or(kind),
            properties: properties.trim_end_matches(']'),
        }
    }

    pub fn property(self, key: &str) -> Option<&'a str> {
        self.properties
            .split(',')
            .filter_map(|item| item.split_once('='))
            .find_map(|(k, v)| (k == key).then_some(v))
    }
    /// Other namespaces have no known vanilla placement or connection rules.
    pub fn custom(self) -> bool {
        self.kind.contains(':')
    }
    /// Sea lanterns and carved lighting blocks are full cubes. Only fixtures
    /// with the registered hanging property depend on a supporting face.
    pub fn lantern_fixture(self) -> bool {
        (self.kind == "lantern" || self.kind.ends_with("_lantern"))
            && violet_core::resources::default_property(self.kind, "hanging").is_some()
    }
    pub fn linked(self, side: Face) -> bool {
        matches!(self.property(side.name()), Some("true" | "low" | "tall"))
    }
    pub fn air(self) -> bool {
        AIR.contains(&self.kind)
    }
    pub fn fluid(self) -> bool {
        matches!(self.kind, "water" | "lava")
    }
    pub fn waterlogged(self) -> bool {
        self.property("waterlogged") == Some("true")
    }
    pub fn flower(self) -> bool {
        matches!(
            self.kind,
            "poppy"
                | "dandelion"
                | "cornflower"
                | "azure_bluet"
                | "oxeye_daisy"
                | "allium"
                | "lily_of_the_valley"
                | "blue_orchid"
                | "sunflower"
                | "rose_bush"
                | "peony"
                | "lilac"
                | "short_grass"
                | "tall_grass"
                | "fern"
                | "large_fern"
                | "pink_petals"
                | "wildflowers"
                | "open_eyeblossom"
                | "closed_eyeblossom"
                | "torchflower"
        )
    }
    pub fn fragile(self) -> bool {
        PLANTS.contains(&self.kind)
            || self.flower()
            || matches!(
                self.kind,
                "fire" | "soul_fire" | "vine" | "redstone_wire" | "wall_torch"
            )
    }
    /// Whether this face can carry a fixture. Narrow posts can only support
    /// centered fixtures on their vertical axis.
    pub fn supports(self, face: Face, center: bool) -> bool {
        let k = self.kind;
        if self.custom() || self.air() || self.fragile() || self.fluid() {
            return false;
        }
        let vertical = matches!(face, Face::Up | Face::Down);
        if Family::of(k).is_some() || k.ends_with("_chain") || k == "chain" {
            return center && vertical && self.property("axis").unwrap_or("y") == "y";
        }
        let surface = |top| face == if top { Face::Up } else { Face::Down };
        if k.ends_with("_slab") {
            let slab = self.property("type").unwrap_or("bottom");
            return slab == "double" || surface(slab == "top");
        }
        if k.ends_with("_stairs") {
            if !vertical {
                return self.property("facing").unwrap_or("north") == face.name()
                    && !self.property("shape").unwrap_or("").starts_with("outer");
            }
            return surface(self.property("half") == Some("top"));
        }
        if k.ends_with("_trapdoor") {
            return self.property("open") != Some("true")
                && surface(self.property("half") == Some("top"));
        }
        if matches!(k, "campfire" | "soul_campfire" | "farmland" | "dirt_path") {
            return face == Face::Down;
        }
        !self.lantern_fixture()
            && !matches!(k, "ladder" | "flower_pot" | "chest" | "end_rod")
            && ![
                "_door",
                "_fence_gate",
                "_carpet",
                "_pressure_plate",
                "_sign",
                "_banner",
                "_button",
                "_torch",
                "_sapling",
                "_tulip",
            ]
            .iter()
            .any(|s| k.ends_with(s))
    }
}

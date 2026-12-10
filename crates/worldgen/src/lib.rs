//! Procedural ground scene (PLAN §3, §7.3, P2): ridges, plain, harbour, city, hills and
//! framing trees, as a flat list of triangles for the bake pass.
//!
//! Everything is deterministic: the same [`SceneParams`] always give the same triangles.
//! Coordinates in the output are monitor UVs (x 0..1 left to right, y 0..1 top to bottom).
//! Internally the generator works in "height units" (y 0..1, x 0..aspect) so a building has
//! the same proportions on any monitor.

mod mesh;
mod noise;
mod rng;
mod scene;

pub use mesh::Vertex;
pub use scene::generate;

/// Material kinds, packed with a 4-bit variant as `kind << 4 | variant`.
pub mod kind {
    pub const NONE: u32 = 0;
    pub const MOUNTAIN: u32 = 1;
    pub const PLAIN: u32 = 2;
    pub const WALL: u32 = 3;
    pub const ROOF: u32 = 4;
    pub const WATER: u32 = 5;
    pub const FOLIAGE: u32 = 6;
    pub const ROAD: u32 = 7;
    pub const TRUNK: u32 = 8;
    pub const HULL: u32 = 9;
    pub const STEEL: u32 = 10;
    pub const HILL: u32 = 11;
    /// A street or pier lamp: a dot that glows once it is dark.
    pub const LAMP: u32 = 12;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// Hills and mountains close this side.
    Ridge,
    /// Water closes this side.
    Harbor,
}

impl Edge {
    pub fn parse(s: &str) -> Option<Edge> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ridge" => Some(Edge::Ridge),
            "harbor" | "harbour" => Some(Edge::Harbor),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum District {
    Downtown,
    Harbor,
    Residential,
}

impl District {
    pub fn parse(s: &str) -> Option<District> {
        match s.trim().to_ascii_lowercase().as_str() {
            "downtown" => Some(District::Downtown),
            "harbor" | "harbour" => Some(District::Harbor),
            "residential" => Some(District::Residential),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneParams {
    pub seed: u64,
    /// Monitor width / height.
    pub aspect: f32,
    /// Horizon height as a fraction of the monitor height, measured from the top (0 = top edge).
    pub horizon: f32,
    pub edge_left: Edge,
    pub edge_right: Edge,
    pub district: District,
    /// Where the city centre sits across the picture, 0..1 of its width (0.5 = middle). A panorama
    /// puts it over the primary monitor.
    pub anchor: f32,
}

impl Default for SceneParams {
    fn default() -> Self {
        SceneParams {
            seed: 42,
            aspect: 16.0 / 9.0,
            horizon: 0.70,
            edge_left: Edge::Ridge,
            edge_right: Edge::Harbor,
            district: District::Downtown,
            anchor: 0.5,
        }
    }
}

/// The triangles to bake, back to front (painter's order).
#[derive(Debug, Clone, PartialEq)]
pub struct GroundScene {
    pub vertices: Vec<Vertex>,
    /// Tallest building top (UV y, smaller = higher); handy for tests and framing checks.
    pub tallest_top: f32,
    pub building_count: u32,
    /// UV y of the far shore of the lake in front of the city (the line the reflections mirror
    /// about); 0 = no lake.
    pub lake_top: f32,
}

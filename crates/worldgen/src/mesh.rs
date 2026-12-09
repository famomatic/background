//! Triangle list builder. Input coordinates are height units; output is monitor UV.

use bytemuck::{Pod, Zeroable};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    /// Monitor UV (0..1, y down).
    pub pos: [f32; 2],
    /// Face-local UV (windows are laid out on it).
    pub local: [f32; 2],
    /// Surface normal x and up components; the viewer-facing component is implied.
    pub normal: [f32; 2],
    /// Depth band: 0 = far haze, 1 = nearest.
    pub depth: f32,
    pub material: u32,
    /// Window grid: columns, rows, seed, enabled (1.0).
    pub win: [f32; 4],
}

#[derive(Clone, Copy)]
pub struct Attr {
    pub material: u32,
    pub normal: [f32; 2],
    pub win: [f32; 4],
}

impl Attr {
    pub fn flat(material: u32, normal: [f32; 2]) -> Attr {
        Attr { material, normal, win: [0.0; 4] }
    }
}

pub fn mat(kind: u32, variant: u32) -> u32 {
    (kind << 4) | (variant & 15)
}

pub struct Mesh {
    pub v: Vec<Vertex>,
    aspect: f32,
}

impl Mesh {
    pub fn new(aspect: f32) -> Mesh {
        Mesh { v: Vec::new(), aspect }
    }

    fn vert(&self, p: [f32; 2], local: [f32; 2], depth: f32, a: Attr) -> Vertex {
        Vertex { pos: [p[0] / self.aspect, p[1]], local, normal: a.normal, depth, material: a.material, win: a.win }
    }

    /// Corners in order: top-left, top-right, bottom-right, bottom-left (for a face seen head-on).
    pub fn quad(&mut self, p: [[f32; 2]; 4], depth: [f32; 4], a: Attr) {
        self.quad_n(p, depth, [a.normal; 4], a);
    }

    /// Like [`quad`](Self::quad) with a normal per corner, interpolated across the face.
    pub fn quad_n(&mut self, p: [[f32; 2]; 4], depth: [f32; 4], normals: [[f32; 2]; 4], a: Attr) {
        let uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let vs: Vec<Vertex> = (0..4)
            .map(|i| {
                let mut v = self.vert(p[i], uv[i], depth[i], a);
                v.normal = normals[i];
                v
            })
            .collect();
        for i in [0, 1, 2, 0, 2, 3] {
            self.v.push(vs[i]);
        }
    }

    pub fn tri(&mut self, p: [[f32; 2]; 3], depth: f32, a: Attr) {
        let uv = [[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]];
        for i in 0..3 {
            let v = self.vert(p[i], uv[i], depth, a);
            self.v.push(v);
        }
    }

    /// A filled circle (blob) as a triangle fan.
    pub fn disc(&mut self, c: [f32; 2], rx: f32, ry: f32, segments: u32, depth: f32, a: Attr) {
        for i in 0..segments {
            let (t0, t1) = (i as f32 / segments as f32, (i + 1) as f32 / segments as f32);
            let pt = |t: f32| [c[0] + rx * (t * std::f32::consts::TAU).cos(), c[1] + ry * (t * std::f32::consts::TAU).sin()];
            self.tri([c, pt(t0), pt(t1)], depth, a);
        }
    }

    /// Fills the area between a height line `pts` (x, y; y down) and `bottom`. Each segment is
    /// shaded by its own slope. `depth_top` / `depth_bottom` interpolate down each column.
    pub fn under_line(&mut self, pts: &[(f32, f32)], bottom: f32, depth_top: f32, depth_bottom: f32, material: u32) {
        // One normal per point (central difference), interpolated along each segment: smooth
        // shading, so the toon ramp draws clean contours instead of one band per segment.
        let normal_at = |i: usize| {
            let (a, b) = (pts[i.saturating_sub(1)], pts[(i + 1).min(pts.len() - 1)]);
            slope_normal(-(b.1 - a.1) / (b.0 - a.0).max(1e-6))
        };
        for i in 0..pts.len() - 1 {
            let ((x0, y0), (x1, y1)) = (pts[i], pts[i + 1]);
            let (n0, n1) = (normal_at(i), normal_at(i + 1));
            self.quad_n(
                [[x0, y0], [x1, y1], [x1, bottom], [x0, bottom]],
                [depth_top, depth_top, depth_bottom, depth_bottom],
                [n0, n1, n1, n0],
                Attr::flat(material, n0),
            );
        }
    }
}

/// Normal (x, up) of a surface that rises `rise` (height per unit x, positive = rising to the
/// right), tilted toward the viewer so slopes read as lit from one side.
pub fn slope_normal(rise: f32) -> [f32; 2] {
    let (x, y, z) = (-rise * 1.2, 0.6f32, 0.7f32);
    let l = (x * x + y * y + z * z).sqrt();
    [x / l, y / l]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slopes_tilt_away_from_the_rising_side() {
        assert!(slope_normal(1.0)[0] < 0.0);
        assert!(slope_normal(-1.0)[0] > 0.0);
        assert_eq!(slope_normal(0.0)[0], 0.0);
        assert!(slope_normal(0.5)[1] > 0.0);
    }

    #[test]
    fn quads_become_two_triangles_in_uv_space() {
        let mut m = Mesh::new(2.0);
        m.quad([[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [0.0, 1.0]], [0.5; 4], Attr::flat(1, [0.0, 0.0]));
        assert_eq!(m.v.len(), 6);
        assert!(m.v.iter().all(|v| (0.0..=1.0).contains(&v.pos[0]) && (0.0..=1.0).contains(&v.pos[1])));
    }
}

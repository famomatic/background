//! The scene itself. Painter's order, far to near:
//! mountains, plain, water and harbour props, city rows, side hills, foreground hill + road,
//! framing trees.

use crate::mesh::{mat, slope_normal, Attr, Mesh};
use crate::noise::{fbm, smoothstep};
use crate::rng::Rng;
use crate::{kind, District, Edge, GroundScene, SceneParams};

const ROWS: usize = 15;

pub fn generate(p: &SceneParams) -> GroundScene {
    let mut g = Gen::new(*p);
    g.mountains();
    g.plain();
    g.side_hills();
    g.water();
    g.city();
    g.bridge();
    g.foreground();
    g.trees();
    GroundScene { vertices: g.mesh.v, tallest_top: g.tallest_top, building_count: g.buildings, lake_top: g.lake_top }
}

struct Gen {
    p: SceneParams,
    mesh: Mesh,
    /// Horizon in height units from the top.
    hy: f32,
    aspect: f32,
    tallest_top: f32,
    buildings: u32,
    /// x range where the city may stand (shores cut it off).
    city_x0: f32,
    city_x1: f32,
    /// Centre and spread of the downtown profile, height scale and house share by district.
    centre: f32,
    sigma: f32,
    height_scale: f32,
    house_bias: f32,
    /// Width of one "screen" of scenery: edge zones, trees and the city's spread use this, not the
    /// whole picture, so a panorama gets a city of the same size and not a stretched one.
    ae: f32,
    lake_top: f32,
    /// x of the city anchor.
    anchor_x: f32,
}

impl Gen {
    fn new(p: SceneParams) -> Gen {
        let a = p.aspect.max(0.3);
        let ae = a.min(1.9);
        let anchor_x = p.anchor.clamp(0.05, 0.95) * a;
        let (centre, sigma, height_scale, house_bias) = match p.district {
            District::Downtown => (0.5, 0.46, 1.0, 0.0),
            District::Harbor => (0.58, 0.24, 0.65, 0.15),
            District::Residential => (0.40, 0.45, 0.32, 0.55),
        };
        let shore = 0.15 * ae;
        Gen {
            p,
            mesh: Mesh::new(a),
            hy: p.horizon.clamp(0.25, 0.92),
            aspect: a,
            tallest_top: 1.0,
            buildings: 0,
            city_x0: if p.edge_left == Edge::Harbor { shore } else { -0.05 * a },
            city_x1: if p.edge_right == Edge::Harbor { a - shore } else { 1.05 * a },
            centre: anchor_x + (centre - 0.5) * ae,
            sigma: sigma * ae,
            height_scale,
            house_bias,
            ae,
            lake_top: 0.0,
            anchor_x,
        }
    }

    fn rng(&self, tag: u64) -> Rng {
        // The district shifts the streams so `split` monitors get different buildings.
        Rng::new(self.p.seed, tag ^ ((self.p.district as u64 + 1) << 40))
    }

    /// 0..1: how close x is to a ridge edge (1 at the edge).
    fn ridge_weight(&self, x: f32) -> f32 {
        let (a, ae) = (self.aspect, self.ae);
        let left = if self.p.edge_left == Edge::Ridge { smoothstep(0.34 * ae, 0.0, x) } else { 0.0 };
        let right = if self.p.edge_right == Edge::Ridge { smoothstep(a - 0.34 * ae, a, x) } else { 0.0 };
        left.max(right)
    }

    fn mountains(&mut self) {
        // Three ridge layers, far to near. Higher and bolder toward a ridge edge, low at a harbour.
        let layers = [(0.030, 0.050, 0.05f32, 1u32), (0.020, 0.062, 0.12, 2), (0.012, 0.070, 0.20, 3)];
        for (li, &(base, amp, depth, variant)) in layers.iter().enumerate() {
            let seed = self.p.seed.wrapping_add(100 + li as u64 * 31);
            let mut pts = Vec::new();
            let n = 160;
            for i in 0..=n {
                let x = -0.05 * self.aspect + 1.10 * self.aspect * i as f32 / n as f32;
                let rw = self.ridge_weight(x);
                let rough = fbm(x * (1.4 + li as f32 * 0.8), seed, 4);
                let lift = 0.19 * rw * (1.0 - li as f32 * 0.22);
                let h = base + amp * rough + lift;
                pts.push((x, self.hy - h));
            }
            self.mesh.under_line(&pts, self.hy + 0.03, depth, depth + 0.04, mat(kind::MOUNTAIN, variant));
        }
    }

    fn plain(&mut self) {
        let (a, hy) = (self.aspect, self.hy);
        let n = Attr::flat(mat(kind::PLAIN, 0), slope_normal(0.0));
        // One big polygon: depth runs from far haze at the horizon to near at the bottom.
        self.mesh.quad(
            [[-0.05 * a, hy], [1.05 * a, hy], [1.05 * a, 1.0], [-0.05 * a, 1.0]],
            [0.10, 0.10, 0.80, 0.80],
            n,
        );
    }

    fn water(&mut self) {
        let (a, hy) = (self.aspect, self.hy);
        // A lake between the city and the foreground: the city stands on the far shore and its
        // reflection (the lit pass mirrors the picture about `lake_top`) fills the water.
        self.lake_top = hy + 0.108;
        self.mesh.quad(
            [[-0.05 * a, self.lake_top], [1.05 * a, self.lake_top], [1.05 * a, 1.0], [-0.05 * a, 1.0]],
            [0.62, 0.62, 0.92, 0.92],
            Attr::flat(mat(kind::WATER, 1), [0.0, 0.8]),
        );
        let shore = 0.15 * self.ae;
        let mut rng = self.rng(7);
        for (side, edge) in [(-1.0f32, self.p.edge_left), (1.0, self.p.edge_right)] {
            if edge != Edge::Harbor {
                continue;
            }
            let (xa, xb) = if side < 0.0 { (-0.05 * a, shore) } else { (a - shore, 1.05 * a) };
            let water = Attr::flat(mat(kind::WATER, 0), [0.0, 0.8]);
            // Water reaches the bottom of the plain; the foreground hill covers the rest.
            self.mesh.quad([[xa, hy], [xb, hy], [xb, hy + 0.18], [xa, hy + 0.18]], [0.42, 0.42, 0.75, 0.75], water);
            // A soft shoreline: sand/embankment strip along the city side.
            let sx = if side < 0.0 { shore } else { a - shore };
            let (x0, x1) = if side < 0.0 { (sx - 0.012, sx + 0.02) } else { (sx - 0.02, sx + 0.012) };
            self.mesh.quad(
                [[x0, hy + 0.004], [x1, hy + 0.004], [x1, hy + 0.17], [x0, hy + 0.17]],
                [0.30, 0.30, 0.70, 0.70],
                Attr::flat(mat(kind::PLAIN, 1), slope_normal(0.0)),
            );
            self.harbour_props(&mut rng, side, xa, xb);
        }
    }

    fn harbour_props(&mut self, rng: &mut Rng, side: f32, xa: f32, xb: f32) {
        let hy = self.hy;
        let span = (xb - xa).abs();
        // Ships: a hull, a cabin and a funnel, drifting at different distances.
        for _ in 0..3 {
            let t = rng.f();
            let x = xa.min(xb) + span * (0.15 + 0.7 * rng.f());
            let y = hy + 0.012 + t * 0.07;
            let s = 0.45 + t * 0.9;
            let (w, h) = (0.075 * s, 0.014 * s);
            let d = 0.18 + t * 0.4;
            let hull = Attr::flat(mat(kind::HULL, rng.int(3)), [0.0, 0.0]);
            self.mesh.quad(
                [[x - w * 0.5, y - h], [x + w * 0.5, y - h], [x + w * 0.4, y], [x - w * 0.45, y]],
                [d; 4],
                hull,
            );
            let cabin = Attr::flat(mat(kind::HULL, 4), [0.0, 0.0]);
            self.mesh.quad(
                [[x - w * 0.2, y - h * 2.2], [x + w * 0.1, y - h * 2.2], [x + w * 0.1, y - h], [x - w * 0.2, y - h]],
                [d; 4],
                cabin,
            );
            let funnel = Attr::flat(mat(kind::HULL, 5), [0.0, 0.0]);
            self.mesh.quad(
                [[x - w * 0.12, y - h * 3.2], [x - w * 0.02, y - h * 3.2], [x - w * 0.02, y - h * 2.2], [x - w * 0.12, y - h * 2.2]],
                [d; 4],
                funnel,
            );
        }
        // A pier running out from the shore and a crane at its root.
        let shore_x = if side < 0.0 { xb } else { xa };
        let dir = -side; // away from the city
        let len = span * rng.range(0.35, 0.6);
        let y = hy + 0.085;
        let pier = Attr::flat(mat(kind::STEEL, 1), [0.0, 0.6]);
        let (x0, x1) = (shore_x, shore_x + dir * len);
        self.mesh.quad([[x0.min(x1), y - 0.006], [x0.max(x1), y - 0.006], [x0.max(x1), y + 0.006], [x0.min(x1), y + 0.006]], [0.5; 4], pier);
        // Lamps along the pier.
        let lamp = Attr::flat(mat(kind::LAMP, 0), [0.0, 0.0]);
        let mut lx = x0.min(x1) + 0.02;
        while lx < x0.max(x1) {
            self.mesh.quad([[lx - 0.0016, y - 0.013], [lx + 0.0016, y - 0.013], [lx + 0.0016, y - 0.0095], [lx - 0.0016, y - 0.0095]], [0.5; 4], lamp);
            lx += 0.035;
        }
        let cx = shore_x + dir * 0.03;
        let steel = Attr::flat(mat(kind::STEEL, 0), [0.0, 0.0]);
        self.mesh.quad([[cx - 0.003, y - 0.075], [cx + 0.003, y - 0.075], [cx + 0.003, y], [cx - 0.003, y]], [0.5; 4], steel);
        self.mesh.quad(
            [[cx - 0.003, y - 0.075], [cx + dir * 0.06, y - 0.075], [cx + dir * 0.06, y - 0.069], [cx - 0.003, y - 0.069]],
            [0.5; 4],
            steel,
        );
    }

    /// Street lamps along the foot of one row of the city.
    fn street_lamps(&mut self, rng: &mut Rng, y: f32, s: f32, depth: f32) {
        let lamp = Attr::flat(mat(kind::LAMP, 0), [0.0, 0.0]);
        let step = s * 0.026;
        let mut x = self.city_x0 + rng.f() * step;
        while x < self.city_x1 {
            if rng.f() < 0.25 + 0.6 * self.density(x) {
                let sz = 0.0007 + 0.0016 * s;
                let yy = y + 0.002 + 0.004 * s * rng.f();
                self.mesh.quad([[x - sz, yy - sz], [x + sz, yy - sz], [x + sz, yy + sz], [x - sz, yy + sz]], [depth; 4], lamp);
            }
            x += step * rng.range(0.7, 1.4);
        }
    }

    fn density(&self, x: f32) -> f32 {
        let d = (x - self.centre) / self.sigma;
        (-d * d).exp()
    }

    fn city(&mut self) {
        let (a, hy) = (self.aspect, self.hy);
        let mut rng = self.rng(11);
        let mut lamp_rng = self.rng(12);
        let _ = a;
        // Landmark towers: a few tall, narrow, near the centre, in the middle rows.
        let towers: Vec<(f32, usize)> = (0..4)
            .map(|i| (self.centre + (rng.f() - 0.5) * 0.30 * self.ae + (i as f32 - 1.5) * 0.06 * self.ae, 5 + rng.int(6) as usize))
            .collect();
        for row in 0..ROWS {
            let t = row as f32 / (ROWS - 1) as f32;
            let y_base = hy + 0.010 + t.powf(1.5) * 0.085;
            let s = 0.20 + 0.80 * t.powf(1.3);
            let depth = 0.12 + 0.68 * t;
            let mut x = self.city_x0 + rng.f() * 0.02;
            while x < self.city_x1 {
                // Towers are narrow slabs, blocks wider, houses low.
                let slab = rng.f() < 0.55;
                let w = s * if slab { rng.range(0.020, 0.044) } else { rng.range(0.040, 0.085) };
                let gap = s * rng.range(-0.004, 0.008);
                let xc = x + w * 0.5;
                // The oblique side face adds 0.3 w on the inner side; keep the whole footprint on land.
                if xc + w * 0.9 > self.city_x1 || xc - w * 0.9 < self.city_x0 {
                    x += w + gap.max(0.0);
                    continue;
                }
                let dens = self.density(xc);
                let edge_fade = smoothstep(self.city_x0, self.city_x0 + 0.10 * self.ae, xc).min(smoothstep(self.city_x1, self.city_x1 - 0.10 * self.ae, xc));
                // Beyond about a screen and a half from the centre it is open country (a panorama).
                let country = 1.0 - smoothstep(0.7 * self.ae, 1.3 * self.ae, (xc - self.centre).abs());
                let present = rng.f() < (0.50 + 0.50 * (0.3 + 0.7 * dens) * (0.5 + 0.5 * edge_fade)) * country.max(0.0);
                if present {
                    // How "downtown" this spot is; the far rows get a boost so a skyline of towers
                    // shows beyond the near blocks.
                    let tall = (dens.powf(1.3) + 0.30 * (1.0 - t)).min(1.2);
                    let roll = rng.f();
                    let house_p = (0.10 + self.house_bias) * (1.2 - dens);
                    if roll < house_p {
                        self.house(&mut rng, xc, y_base, w * 1.3, s, depth, t);
                    } else {
                        let mut h = if slab {
                            s * (0.05 + 0.40 * tall * tall * rng.range(0.35, 1.0)) * self.height_scale.max(0.5)
                        } else {
                            s * (0.03 + 0.12 * tall * rng.range(0.3, 1.0)) * self.height_scale.max(0.5)
                        };
                        let mut landmark = false;
                        for &(tx, trow) in &towers {
                            if trow == row && (tx - xc).abs() < w * 0.9 {
                                h = s * rng.range(0.50, 0.70) * self.height_scale.max(0.7);
                                landmark = true;
                            }
                        }
                        // Never poke above the top of the screen.
                        h = h.min(y_base - 0.08);
                        self.skyscraper(&mut rng, xc, y_base, w, h, s, depth, t, landmark);
                    }
                }
                x += w + gap;
            }
            self.street_lamps(&mut lamp_rng, y_base, s, depth);
        }
    }

    /// One box with an oblique side: front face, side face toward the middle of the picture and a
    /// roof. Returns the y of the roof's front edge.
    #[allow(clippy::too_many_arguments)]
    fn block(&mut self, rng: &mut Rng, xc: f32, y: f32, w: f32, h: f32, s: f32, depth: f32, variant: u32, seed: f32, windows: bool) -> f32 {
        let top = y - h;
        let side = if xc < self.anchor_x { 1.0f32 } else { -1.0 };
        let (dx, dy) = (side * w * 0.30, w * 0.12);
        let xe = xc + side * w * 0.5;
        let (xl, xr) = (xc - w * 0.5, xc + w * 0.5);
        let cols = (w / (0.0105 * s)).round().max(1.0);
        let rows = (h / (0.0150 * s)).round().max(1.0);
        let d = [depth; 4];
        let on = if windows { 1.0 } else { 0.0 };
        self.mesh.quad(
            [[xl, top], [xr, top], [xr + dx, top - dy], [xl + dx, top - dy]],
            d,
            Attr::flat(mat(kind::ROOF, rng.int(4)), [0.0, 1.0]),
        );
        self.mesh.quad(
            [[xe, top], [xe + dx, top - dy], [xe + dx, y - dy], [xe, y]],
            d,
            Attr { material: mat(kind::WALL, variant), normal: [side, 0.0], win: [(w * 0.3 / (0.0105 * s)).round().max(1.0), rows, seed + 1.0, on] },
        );
        self.mesh.quad(
            [[xl, top], [xr, top], [xr, y], [xl, y]],
            d,
            Attr { material: mat(kind::WALL, variant), normal: [0.0, 0.0], win: [cols, rows, seed, on] },
        );
        top
    }

    /// A building of one of several shapes: slab, stepped tower, spire, twin, slanted top.
    #[allow(clippy::too_many_arguments)]
    fn skyscraper(&mut self, rng: &mut Rng, xc: f32, y: f32, w: f32, h: f32, s: f32, depth: f32, t: f32, landmark: bool) {
        self.buildings += 1;
        let variant = rng.int(6);
        let seed = rng.f() * 1000.0;
        let style = if landmark { 1 + rng.int(2) } else if h > 0.16 * s { rng.int(5) } else { 0 };
        let top;
        match style {
            // Stepped: the tower narrows in two setbacks.
            1 => {
                let (h1, h2) = (h * 0.58, h * 0.28);
                self.block(rng, xc, y, w, h1, s, depth, variant, seed, true);
                self.block(rng, xc, y - h1, w * 0.76, h2, s, depth, variant, seed + 3.0, true);
                top = self.block(rng, xc, y - h1 - h2, w * 0.52, h - h1 - h2, s, depth, variant, seed + 7.0, true);
            }
            // Spire: a plain tower with a tapered glass cap and an antenna.
            2 => {
                let hb = h * 0.86;
                let t0 = self.block(rng, xc, y, w, hb, s, depth, variant, seed, true);
                let side = if xc < self.anchor_x { 1.0f32 } else { -1.0 };
                let (dx, dy) = (side * w * 0.30, w * 0.12);
                let cap = h - hb;
                let cx = xc + dx * 0.5;
                self.mesh.tri(
                    [[xc - w * 0.5, t0], [xc + w * 0.5, t0], [cx, t0 - dy - cap * 1.1]],
                    depth,
                    Attr::flat(mat(kind::WALL, variant), [0.0, 0.35]),
                );
                top = t0 - cap * 1.1;
            }
            // Twin: two slabs of different height side by side.
            3 => {
                let (w1, w2) = (w * 0.56, w * 0.44);
                let (ha, hb) = (h * rng.range(0.7, 1.0), h * rng.range(0.45, 0.8));
                let ta = self.block(rng, xc - w * 0.22, y, w1, ha, s, depth, variant, seed, true);
                let tb = self.block(rng, xc + w * 0.28, y, w2, hb, s, depth, variant, seed + 5.0, true);
                top = ta.min(tb);
            }
            // Slanted top: the front edge is cut at an angle.
            4 => {
                let t0 = self.block(rng, xc, y, w, h * 0.9, s, depth, variant, seed, true);
                let cut = w * rng.range(0.25, 0.55) * if rng.f() < 0.5 { 1.0 } else { -1.0 };
                let (xl, xr) = (xc - w * 0.5, xc + w * 0.5);
                let (ya, yb) = if cut > 0.0 { (t0 - cut * 0.9, t0) } else { (t0, t0 + cut * 0.9) };
                self.mesh.quad(
                    [[xl, ya], [xr, yb], [xr, t0], [xl, t0]],
                    [depth; 4],
                    Attr { material: mat(kind::WALL, variant), normal: [0.0, 0.0], win: [(w / (0.0105 * s)).round().max(1.0), 2.0, seed, 1.0] },
                );
                top = ya.min(yb);
            }
            // A plain slab.
            _ => {
                top = self.block(rng, xc, y, w, h, s, depth, variant, seed, true);
            }
        }
        // Rooftop clutter on bigger buildings: machinery boxes.
        if h > 0.10 * s && style != 2 && rng.f() < 0.6 {
            let bw = w * rng.range(0.18, 0.32);
            let bx = xc + (rng.f() - 0.5) * w * 0.5;
            let (bh, bv) = (bw * rng.range(0.5, 1.0), rng.int(6));
            self.block(rng, bx, top - w * 0.12, bw, bh, s, depth, bv, seed + 11.0, false);
        }
        // A mast on tall ones.
        if h > 0.20 * s && t > 0.1 && style != 3 {
            let ax = xc + if xc < self.anchor_x { w * 0.15 } else { -w * 0.15 };
            let mh = h * rng.range(0.10, 0.22);
            self.mesh.quad(
                [[ax - w * 0.025, top - w * 0.12 - mh], [ax + w * 0.025, top - w * 0.12 - mh], [ax + w * 0.025, top - w * 0.12], [ax - w * 0.025, top - w * 0.12]],
                [depth; 4],
                Attr::flat(mat(kind::STEEL, 2), [0.0, 0.0]),
            );
            self.tallest_top = self.tallest_top.min(top - w * 0.12 - mh);
        }
        self.tallest_top = self.tallest_top.min(top);
    }

    #[allow(clippy::too_many_arguments)]
    fn house(&mut self, rng: &mut Rng, xc: f32, y: f32, w: f32, s: f32, depth: f32, _t: f32) {
        self.buildings += 1;
        let h = s * rng.range(0.018, 0.034);
        let (xl, xr) = (xc - w * 0.5, xc + w * 0.5);
        let d = [depth; 4];
        let variant = rng.int(6);
        let seed = rng.f() * 1000.0;
        self.mesh.quad(
            [[xl, y - h], [xr, y - h], [xr, y], [xl, y]],
            d,
            Attr { material: mat(kind::WALL, variant), normal: [0.0, 0.0], win: [(w / (0.012 * s)).round().max(1.0), 1.0, seed, 1.0] },
        );
        // Gabled roof, a touch wider than the walls.
        let rh = h * 0.7;
        self.mesh.tri([[xl - w * 0.06, y - h], [xr + w * 0.06, y - h], [xc, y - h - rh]], depth, Attr::flat(mat(kind::ROOF, rng.int(4)), [0.0, 0.7]));
    }

    fn side_hills(&mut self) {
        let a = self.aspect;
        for (side, edge) in [(-1.0f32, self.p.edge_left), (1.0, self.p.edge_right)] {
            if edge != Edge::Ridge {
                continue;
            }
            let seed = self.p.seed.wrapping_add(900 + if side < 0.0 { 0 } else { 55 });
            let mut pts = Vec::new();
            let n = 90;
            for i in 0..=n {
                let x = -0.05 * a + 1.10 * a * i as f32 / n as f32;
                let w = self.ridge_weight(x);
                let bump = 0.24 * w.powf(0.9) * (0.75 + 0.5 * fbm(x * 2.3, seed, 3));
                // Only where the ridge rises: below the flat part the lake (or plain) shows.
                pts.push((x, (self.hy + 0.085) - bump));
            }
            if pts.len() < 2 {
                continue;
            }
            // Only the part of the line that rises above the plain matters; keep all of it, it is cheap.
            self.mesh.under_line(&pts, 1.0, 0.45, 0.85, mat(kind::HILL, 1));
        }
    }

    /// A road bridge from the foreground across the lake to the city: deck, side girders, railings
    /// and lamp posts, in perspective (it narrows toward the far shore).
    fn bridge(&mut self) {
        let (ae, top) = (self.ae, self.lake_top);
        if top <= 0.0 {
            return;
        }
        let deck = Attr::flat(mat(kind::ROAD, 1), slope_normal(0.0));
        let girder = Attr::flat(mat(kind::STEEL, 0), [0.0, 0.0]);
        let rail = Attr::flat(mat(kind::STEEL, 2), [0.0, 0.0]);
        let lamp = Attr::flat(mat(kind::LAMP, 0), [0.0, 0.0]);
        let (fx, nx) = (self.anchor_x + 0.05 * ae, self.anchor_x + 0.20 * ae); // centre x at the far and near end
        let n = 24;
        let at = |t: f32| {
            let y = top + (1.06 - top) * t.powf(1.25);
            let x = fx + (nx - fx) * t.powf(1.25);
            let half = 0.010 + 0.085 * t.powf(1.25);
            let depth = 0.55 + 0.40 * t;
            (x, y, half, depth)
        };
        let mut prev = at(0.0);
        for i in 1..=n {
            let cur = at(i as f32 / n as f32);
            let (px, py, ph, pd) = prev;
            let (x, y, h, d) = cur;
            // Girder: the dark face of the deck's edge, below it.
            let g0 = ph * 0.22;
            let g1 = h * 0.22;
            self.mesh.quad([[px - ph, py], [px + ph, py], [x + h, y], [x - h, y]], [pd, pd, d, d], deck);
            self.mesh.quad([[px - ph, py], [px + ph, py], [x + h, y], [x - h, y]], [pd, pd, d, d], deck);
            self.mesh.quad([[px - ph, py], [px + ph, py], [px + ph, py + g0], [px - ph, py + g0]], [pd; 4], girder);
            self.mesh.quad([[px - ph, py + g0], [px + ph, py + g0], [x + h, y + g1], [x - h, y + g1]], [pd, pd, d, d], girder);
            // Railings: thin walls along both edges.
            let rh = ph * 0.34;
            let rh2 = h * 0.34;
            for side in [-1.0f32, 1.0] {
                self.mesh.quad(
                    [[px + side * ph, py - rh], [px + side * ph * 0.97, py - rh], [x + side * h * 0.97, y - rh2], [x + side * h, y - rh2]],
                    [pd, pd, d, d],
                    rail,
                );
            }
            // A lamp post every third segment.
            if i % 3 == 0 {
                for side in [-1.0f32, 1.0] {
                    let (lx, ly, lh) = (x + side * h, y, h * 0.9);
                    self.mesh.quad(
                        [[lx - h * 0.04, ly - lh], [lx + h * 0.04, ly - lh], [lx + h * 0.04, ly], [lx - h * 0.04, ly]],
                        [d; 4],
                        rail,
                    );
                    let sz = h * 0.035 + 0.0006;
                    self.mesh.quad([[lx - sz, ly - lh - sz], [lx + sz, ly - lh - sz], [lx + sz, ly - lh + sz], [lx - sz, ly - lh + sz]], [d; 4], lamp);
                }
            }
            prev = cur;
        }
    }

    fn foreground(&mut self) {
        let a = self.aspect;
        let seed = self.p.seed.wrapping_add(1300);
        let mut pts = Vec::new();
        let n = 120;
        for i in 0..=n {
            let x = -0.05 * a + 1.10 * a * i as f32 / n as f32;
            let edge = smoothstep(0.30 * self.ae, 0.0, x).max(smoothstep(a - 0.30 * self.ae, a, x));
            let y = 0.985 + 0.012 * (fbm(x * 1.6, seed, 3) - 0.5) * 2.0 - 0.07 * edge;
            pts.push((x, y));
        }
        self.mesh.under_line(&pts, 1.0, 0.92, 1.0, mat(kind::HILL, 0));
        // A road winding from the bottom toward the city.
        let road = Attr::flat(mat(kind::ROAD, 0), slope_normal(0.0));
        let mut prev: Option<(f32, f32, f32)> = None;
        for i in 0..=14 {
            let t = i as f32 / 14.0; // 0 = bottom, 1 = far
            let y = 1.0 - t * 0.04;
            let sway = (t * 5.0).sin() * 0.045 * (1.0 - t * 0.4);
            let x = self.anchor_x + 0.08 * self.ae + sway - t * 0.05;
            let half = 0.085 * (1.0 - t * 0.82);
            if let Some((py, px, ph)) = prev {
                self.mesh.quad([[px - ph, py], [px + ph, py], [x + half, y], [x - half, y]], [0.96; 4], road);
            }
            prev = Some((y, x, half));
        }
    }

    fn trees(&mut self) {
        let a = self.aspect;
        let mut rng = self.rng(23);
        // Dark masses of trees frame both sides; bigger and closer on the outside.
        for side in [-1.0f32, 1.0] {
            let count = 3 + rng.int(2);
            for i in 0..count {
                let off = (0.012 + 0.052 * i as f32 + rng.f() * 0.02) * self.ae * 1.4;
                let x = if side < 0.0 { off } else { a - off };
                let k = 1.0 - i as f32 / count as f32;
                let scale = 0.7 + 0.8 * k + rng.range(-0.1, 0.1);
                let base = 0.99 - rng.f() * 0.03;
                self.tree(&mut rng, x, base, scale);
            }
        }
    }

    fn tree(&mut self, rng: &mut Rng, x: f32, base_y: f32, s: f32) {
        let trunk_h = 0.10 * s;
        let trunk = Attr::flat(mat(kind::TRUNK, 0), [0.0, 0.0]);
        self.mesh.quad(
            [[x - 0.008 * s, base_y - trunk_h], [x + 0.008 * s, base_y - trunk_h], [x + 0.011 * s, base_y], [x - 0.011 * s, base_y]],
            [1.0; 4],
            trunk,
        );
        // Foliage: overlapping lobes, lighter on top. The variant picks the shade.
        for lobe in 0..6 {
            let ang = lobe as f32 * 1.05 + rng.f();
            let r = (0.035 + 0.03 * rng.f()) * s;
            let cx = x + ang.cos() * 0.04 * s;
            let cy = base_y - trunk_h - 0.045 * s + ang.sin() * 0.04 * s;
            let variant = if cy < base_y - trunk_h - 0.06 * s { 1 } else { 0 };
            self.mesh.disc([cx, cy], r, r * 0.92, 14, 1.0, Attr::flat(mat(kind::FOLIAGE, variant), [(ang.cos()) * 0.5, 0.35 - ang.sin() * 0.4]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Vertex;

    fn scene(p: SceneParams) -> GroundScene {
        generate(&p)
    }

    fn kinds_near_x(v: &[Vertex], x0: f32, x1: f32) -> Vec<u32> {
        let mut k: Vec<u32> = v.iter().filter(|v| v.pos[0] >= x0 && v.pos[0] <= x1).map(|v| v.material >> 4).collect();
        k.sort();
        k.dedup();
        k
    }

    #[test]
    fn a_panorama_keeps_the_city_a_normal_size_around_its_anchor() {
        let wide = scene(SceneParams { aspect: 5.0, anchor: 0.2, ..SceneParams::default() });
        let xs: Vec<f32> = wide.vertices.iter().filter(|v| v.material >> 4 == kind::WALL).map(|v| v.pos[0] * 5.0).collect();
        let (lo, hi) = xs.iter().fold((f32::MAX, f32::MIN), |(l, h), x| (l.min(*x), h.max(*x)));
        // Anchored at x = 1.0 (a fifth of 5.0): buildings reach about 1.3 screens either way, then open country.
        assert!(hi < 1.0 + 1.3 * 1.9 + 0.3, "city runs on to {hi}");
        assert!(lo >= -0.3 && (lo + hi) / 2.0 < 5.0 * 0.45, "city between {lo} and {hi}");
    }

    #[test]
    fn there_is_a_lake_between_the_city_and_the_foreground() {
        let g = scene(SceneParams::default());
        assert!(g.lake_top > SceneParams::default().horizon && g.lake_top < 0.95, "{}", g.lake_top);
        let lake: Vec<&Vertex> = g.vertices.iter().filter(|v| v.material == (kind::WATER << 4 | 1)).collect();
        assert!(!lake.is_empty());
        // Every building stands on the far shore: its foot is above the lake's top edge.
        let city_bottom = g.vertices.iter().filter(|v| v.material >> 4 == kind::WALL).map(|v| v.pos[1]).fold(0.0, f32::max);
        assert!(city_bottom <= g.lake_top + 0.005, "city reaches {city_bottom}, lake starts {}", g.lake_top);
    }

    #[test]
    fn a_bridge_crosses_the_lake_and_narrows_toward_the_city() {
        let g = scene(SceneParams::default());
        let deck: Vec<&Vertex> = g.vertices.iter().filter(|v| v.material == (kind::ROAD << 4 | 1)).collect();
        assert!(deck.len() > 50, "{} deck vertices", deck.len());
        let (top, bottom) = (deck.iter().map(|v| v.pos[1]).fold(f32::MAX, f32::min), deck.iter().map(|v| v.pos[1]).fold(0.0, f32::max));
        assert!((top - g.lake_top).abs() < 0.01 && bottom > 1.0, "deck spans {top}..{bottom}");
        let width_at = |y0: f32, y1: f32| {
            let xs: Vec<f32> = deck.iter().filter(|v| v.pos[1] >= y0 && v.pos[1] <= y1).map(|v| v.pos[0]).collect();
            xs.iter().cloned().fold(f32::MIN, f32::max) - xs.iter().cloned().fold(f32::MAX, f32::min)
        };
        assert!(width_at(0.97, 1.1) > width_at(g.lake_top, g.lake_top + 0.03) * 3.0, "no perspective");
    }

    #[test]
    fn there_are_street_lamps() {
        let g = scene(SceneParams::default());
        let n = g.vertices.iter().filter(|v| v.material >> 4 == kind::LAMP).count();
        assert!(n > 60, "{n} lamp vertices");
    }

    #[test]
    fn same_seed_gives_the_same_city() {
        let p = SceneParams::default();
        assert_eq!(scene(p), scene(p));
    }

    #[test]
    fn a_different_seed_gives_a_different_city() {
        let a = scene(SceneParams::default());
        let b = scene(SceneParams { seed: 43, ..SceneParams::default() });
        assert_ne!(a.vertices, b.vertices);
        assert_ne!(a.tallest_top, b.tallest_top);
    }

    #[test]
    fn every_vertex_is_finite_and_inside_the_extended_frame() {
        for aspect in [1.0, 16.0 / 9.0, 32.0 / 9.0] {
            let s = scene(SceneParams { aspect, ..SceneParams::default() });
            assert!(s.vertices.len() > 5_000 && s.vertices.len() % 3 == 0, "{} vertices", s.vertices.len());
            for v in &s.vertices {
                assert!(v.pos.iter().all(|c| c.is_finite()) && v.normal.iter().all(|c| c.is_finite()));
                assert!(v.pos[0] > -0.3 && v.pos[0] < 1.3 && v.pos[1] > -0.1 && v.pos[1] < 1.1, "{:?}", v.pos);
                assert!((0.0..=1.0).contains(&v.depth));
            }
        }
    }

    /// UV x extent of all vertices of one material kind.
    fn extent(v: &[Vertex], k: u32) -> Option<(f32, f32)> {
        // (The lake in front of the city is water too, variant 1; these tests are about the harbour.)
        let xs: Vec<f32> = v.iter().filter(|v| v.material >> 4 == k && !(k == kind::WATER && v.material & 15 == 1)).map(|v| v.pos[0]).collect();
        (!xs.is_empty()).then(|| (xs.iter().cloned().fold(f32::MAX, f32::min), xs.iter().cloned().fold(f32::MIN, f32::max)))
    }

    #[test]
    fn a_harbour_edge_is_closed_by_water_and_a_ridge_edge_by_hills() {
        let s = scene(SceneParams { edge_left: Edge::Ridge, edge_right: Edge::Harbor, ..SceneParams::default() });
        // Water covers the right edge (it spans past the frame) and starts well inside it.
        let (w0, w1) = extent(&s.vertices, kind::WATER).expect("water");
        assert!(w0 < 0.9 && w1 >= 1.0, "water spans {w0}..{w1}");
        // No building stands in the harbour.
        let wall_max = s.vertices.iter().filter(|v| v.material >> 4 == kind::WALL).map(|v| v.pos[0]).fold(0.0, f32::max);
        assert!(wall_max < w0 + 0.01, "buildings reach {wall_max}, water starts at {w0}");
        // The left edge is closed by hills and mountains and has no water.
        let left = kinds_near_x(&s.vertices, 0.0, 0.07);
        assert!(left.contains(&kind::HILL) && left.contains(&kind::MOUNTAIN), "{left:?}");
        assert!(extent(&s.vertices, kind::WATER).unwrap().0 > 0.5, "water on the ridge side");
        // Mirrored.
        let m = scene(SceneParams { edge_left: Edge::Harbor, edge_right: Edge::Ridge, ..SceneParams::default() });
        let (m0, m1) = extent(&m.vertices, kind::WATER).unwrap();
        assert!(m0 <= 0.0 && m1 > 0.1 && m1 < 0.5, "mirrored water {m0}..{m1}");
        assert!(kinds_near_x(&m.vertices, 0.93, 1.0).contains(&kind::HILL));
        // Two harbours: water on both sides.
        let both = scene(SceneParams { edge_left: Edge::Harbor, edge_right: Edge::Harbor, ..SceneParams::default() });
        let (b0, b1) = extent(&both.vertices, kind::WATER).unwrap();
        assert!(b0 <= 0.0 && b1 >= 1.0);
    }

    #[test]
    fn density_falls_away_from_the_centre() {
        let s = scene(SceneParams { edge_left: Edge::Ridge, edge_right: Edge::Ridge, ..SceneParams::default() });
        let count = |x0: f32, x1: f32| s.vertices.iter().filter(|v| v.material >> 4 == kind::WALL && v.pos[0] >= x0 && v.pos[0] < x1).count();
        let centre = count(0.40, 0.60);
        let outskirts = count(0.0, 0.12) + count(0.88, 1.0);
        assert!(centre > outskirts, "centre {centre} vs outskirts {outskirts}");
        // Downtown towers are taller than the outskirts.
        let top = |x0: f32, x1: f32| s.vertices.iter().filter(|v| v.material >> 4 == kind::WALL && v.pos[0] >= x0 && v.pos[0] < x1).map(|v| v.pos[1]).fold(1.0, f32::min);
        assert!(top(0.40, 0.60) < top(0.0, 0.15), "{} vs {}", top(0.40, 0.60), top(0.0, 0.15));
    }

    #[test]
    fn there_is_a_landmark_tower_and_the_city_sits_below_the_horizon_band() {
        let s = scene(SceneParams::default());
        assert!(s.tallest_top < 0.55, "tallest top {}", s.tallest_top);
        assert!(s.tallest_top > 0.0, "a tower pokes out of the frame");
        assert!(s.building_count > 100);
        // Buildings never start above the horizon line (their bases are on the plain).
        let hy = SceneParams::default().horizon;
        assert!(s.vertices.iter().filter(|v| v.material >> 4 == kind::WALL && v.win[3] > 0.0).all(|v| v.pos[1] < hy + 0.2));
    }

    #[test]
    fn districts_differ_and_the_residential_one_is_lower() {
        let d = scene(SceneParams { district: District::Downtown, ..SceneParams::default() });
        let r = scene(SceneParams { district: District::Residential, ..SceneParams::default() });
        assert_ne!(d.vertices, r.vertices);
        assert!(r.tallest_top > d.tallest_top, "residential {} downtown {}", r.tallest_top, d.tallest_top);
    }

    #[test]
    fn nearer_rows_come_later_in_painters_order() {
        let s = scene(SceneParams::default());
        // Among wall triangles, depth never decreases by much from one building to the next row:
        // check the first and last quarter instead of every pair.
        let walls: Vec<f32> = s.vertices.iter().filter(|v| v.material >> 4 == kind::WALL && v.win[3] > 0.0).map(|v| v.depth).collect();
        let (a, b) = (walls.len() / 4, walls.len() * 3 / 4);
        let mean = |x: &[f32]| x.iter().sum::<f32>() / x.len() as f32;
        assert!(mean(&walls[..a]) < mean(&walls[b..]));
    }

    #[test]
    fn parsing_edges_and_districts() {
        assert_eq!(Edge::parse("Ridge"), Some(Edge::Ridge));
        assert_eq!(Edge::parse("harbour"), Some(Edge::Harbor));
        assert_eq!(Edge::parse("auto"), None);
        assert_eq!(District::parse("downtown"), Some(District::Downtown));
        assert_eq!(District::parse("x"), None);
    }
}

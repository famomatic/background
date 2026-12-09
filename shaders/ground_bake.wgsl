// P2 bake pass: rasterises the ground triangles into the G-buffer.
//   0 material  R8Uint     kind << 4 | variant, 0 = nothing (sky)
//   1 depth     R16Float   0 = far haze, 1 = nearest
//   2 normal    Rg8Unorm   (x, up) * 0.5 + 0.5; the viewer-facing part is implied
//   3 emissive  Rg8Unorm   r = window mask, g = per-window id (blink group, lighting order)

// x: left edge of this monitor's slice of the scene (0..1), y: 1 / slice width. A panorama bakes one
// wide scene on every monitor, each showing its own part.
struct Slice { v: vec4<f32> };
@group(0) @binding(0) var<uniform> S: Slice;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) local: vec2<f32>,
    @location(2) normal: vec2<f32>,
    @location(3) depth: f32,
    @location(4) material: u32,
    @location(5) win: vec4<f32>,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) normal: vec2<f32>,
    @location(2) depth: f32,
    @location(3) @interpolate(flat) material: u32,
    @location(4) @interpolate(flat) win: vec4<f32>,
};

@vertex
fn vs(v: VsIn) -> VsOut {
    var o: VsOut;
    o.pos = vec4<f32>((v.pos.x - S.v.x) * S.v.y * 2.0 - 1.0, 1.0 - v.pos.y * 2.0, 0.0, 1.0);
    o.local = v.local;
    o.normal = v.normal;
    o.depth = v.depth;
    o.material = v.material;
    o.win = v.win;
    return o;
}

struct FsOut {
    @location(0) material: u32,
    @location(1) depth: f32,
    @location(2) normal: vec2<f32>,
    @location(3) emissive: vec2<f32>,
};

fn hash(p: vec2<f32>, seed: f32) -> f32 {
    var q = fract(vec3<f32>(p.x, p.y, seed) * vec3<f32>(0.1031, 0.1030, 0.0973));
    q = q + dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

@fragment
fn fs(i: VsOut) -> FsOut {
    var o: FsOut;
    o.material = i.material;
    o.depth = i.depth;
    o.normal = i.normal * 0.5 + 0.5;

    var mask = 0.0;
    var id = 0.0;
    if (i.win.w > 0.5) {
        let grid = i.win.xy;
        let cell = i.local * grid;
        let f = fract(cell);
        let c = floor(cell);
        // Walls keep a margin: a plinth below, a cornice above, and a frame around each pane.
        let inside = step(0.22, f.x) * step(f.x, 0.78) * step(0.28, f.y) * step(f.y, 0.78);
        let band = step(0.06, i.local.y) * step(i.local.y, 0.94);
        // Panes smaller than a few pixels turn to mush: fade them out with distance.
        let cell_px = 1.0 / max(fwidth(i.local.x) * grid.x, 1e-5);
        let fade = smoothstep(2.0, 4.5, cell_px);
        mask = inside * band * fade;
        id = hash(c, i.win.z);
    }
    o.emissive = vec2<f32>(mask, id);
    return o;
}

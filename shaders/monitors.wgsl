// P0 test pattern: one flat-coloured rectangle per virtual monitor.
// Replaced by the real scene passes from P1 on.

struct Globals {
    window: vec2<f32>, // window size in pixels
    time: f32,
    _pad: f32,
};
@group(0) @binding(0) var<uniform> g: Globals;

struct Inst {
    @location(0) rect: vec4<f32>,  // x, y, w, h in window pixels (y down)
    @location(1) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) color: vec3<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, inst: Inst) -> VsOut {
    var corner = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let uv = corner[vi];
    let px = inst.rect.xy + uv * inst.rect.zw;
    let ndc = vec2<f32>(px.x / g.window.x * 2.0 - 1.0, 1.0 - px.y / g.window.y * 2.0);
    var o: VsOut;
    o.pos = vec4<f32>(ndc, 0.0, 1.0);
    o.uv = uv;
    o.size = inst.rect.zw;
    o.color = inst.color.rgb;
    return o;
}

@fragment
fn fs(i: VsOut) -> @location(0) vec4<f32> {
    // Darker 3 px frame so each monitor's extent is visible.
    let d = min(min(i.uv.x, 1.0 - i.uv.x) * i.size.x, min(i.uv.y, 1.0 - i.uv.y) * i.size.y);
    let frame = 1.0 - step(3.0, d) * 0.0 - (1.0 - step(3.0, d)) * 0.45;
    return vec4<f32>(i.color * frame, 1.0);
}

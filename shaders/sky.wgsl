// P1 sky: gradient, stars, sun, moon, and the cumulus field.
// Everything is drawn in "sky space" (centimetres): x along the layout, y up from the
// horizon, so the sun, moon and clouds line up across monitors. Colours are authored
// in sRGB and written as-is. The ground comes from the lit-ground texture (ground_*.wgsl).

struct Globals {
    win: vec4<f32>,      // window w, h, time (s), degrees of elevation per cm
    sun: vec4<f32>,      // x, y (cm), visible, window bloom strength
    moon: vec4<f32>,     // x, y (cm), visible, phase 0..1
    zenith: vec4<f32>,
    horizon: vec4<f32>,  // rgb, god-ray strength
    glow: vec4<f32>,     // rgb, strength
    sun_col: vec4<f32>,
    cloud_lit: vec4<f32>,
    cloud_shade: vec4<f32>,
    params: vec4<f32>,   // star alpha, night, cloud cover, wind offset (cm)
    dims: vec4<f32>,     // sky width (cm), lattice cells across, edge softness, cloud layer scroll since its last redraw (cm)
    fx: vec4<f32>,       // front layer: kind (1 rain, 2 snow), intensity, slant, lightning flash
    audio: vec4<f32>,    // low, mid, high level, reaction strength
};
@group(0) @binding(0) var<uniform> g: Globals;
@group(1) @binding(0) var lit: texture_2d_array<f32>; // this monitor's ground: layer 0 lit ground (alpha 0 = sky; mip 1 = window glow), layer 1 window/lamp light
@group(1) @binding(1) var lit_s: sampler;
@group(1) @binding(2) var clouds: texture_2d<f32>;    // premultiplied cloud layer, drawn at low resolution by fs_cloud

struct Inst {
    @location(0) rect: vec4<f32>, // window pixels: x, y, w, h (y down)
    @location(1) sky: vec4<f32>,  // sky x of the left edge, height of the top edge, w, h (cm)
    @location(2) flags: vec4<f32>, // x: 1 = the monitor has lit ground
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) sky: vec4<f32>,
    @location(2) @interpolate(flat) flags: vec4<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, inst: Inst) -> VsOut {
    var corner = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let uv = corner[vi];
    let px = inst.rect.xy + uv * inst.rect.zw;
    let ndc = vec2<f32>(px.x / g.win.x * 2.0 - 1.0, 1.0 - px.y / g.win.y * 2.0);
    var o: VsOut;
    o.pos = vec4<f32>(ndc, 0.0, 1.0);
    o.uv = uv;
    o.sky = inst.sky;
    o.flags = inst.flags;
    return o;
}

// ---- noise -------------------------------------------------------------------------

fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

// A cheap hash (one multiply-xorshift round), 0..1: everything evaluated per pixel uses it.
fn hf(a: i32, b: i32) -> f32 {
    var h = u32(a) * 0x27d4eb2du ^ u32(b) * 0x165667b1u;
    h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
    h = h ^ (h >> 12u);
    return f32(h & 0xffffu) / 65535.0;
}

fn hash2(p: vec2<i32>) -> f32 {
    return hf(p.x, p.y);
}

fn hashf(p: vec2<f32>) -> f32 {
    return hf(i32(floor(p.x)), i32(floor(p.y)));
}

// Value noise that repeats every `n` cells in x, so the cloud field wraps around the sky.
fn vnoise(p: vec2<f32>, n: i32) -> f32 {
    let i = vec2<i32>(i32(floor(p.x)), i32(floor(p.y)));
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let x0 = ((i.x % n) + n) % n;
    let x1 = (x0 + 1) % n;
    let a = hash2(vec2<i32>(x0, i.y));
    let b = hash2(vec2<i32>(x1, i.y));
    let c = hash2(vec2<i32>(x0, i.y + 1));
    let d = hash2(vec2<i32>(x1, i.y + 1));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// ---- clouds -------------------------------------------------------------------------

// ---- audio ----------------------------------------------------------------------------

// How much a window's light is scaled by the music (PLAN §6.2): the id splits the windows into
// groups. Most follow the mids by flickering on and off, some sparkle with the highs, the rest
// swell gently with the bass. Silent = 1.
fn window_gain(id: f32) -> f32 {
    let react = g.audio.w;
    if (react < 0.001) { return 1.0; }
    let grp = fract(id * 7.13 + 0.37);
    let h1 = fract(id * 91.7 + 0.13);
    let h2 = fract(id * 53.3 + 0.71);
    if (grp < 0.55) {
        // Mids: each window re-rolls about every 0.6 s (its own clock) and eases between rolls.
        // Mostly it stays as it is, some flare up, a few dip: the scene never goes dark overall.
        let tt = g.win.z * 1.6 + h1 * 10.0;
        let k = i32(floor(tt));
        let blend = smoothstep(0.6, 1.0, fract(tt));
        let m = g.audio.y;
        let w = i32(id * 4096.0);
        let p_up = 0.15 + 0.35 * m;
        let p_down = 0.08 + 0.12 * m;
        let up = 1.0 + react * m * 1.4;
        let down = 1.0 - react * m * 0.6;
        let n0 = hash2(vec2<i32>(w, k));
        let n1 = hash2(vec2<i32>(w, k + 1));
        let a = select(select(1.0, down, n0 > 1.0 - p_down), up, n0 < p_up);
        let b = select(select(1.0, down, n1 > 1.0 - p_down), up, n1 < p_up);
        return mix(a, b, blend);
    }
    if (grp < 0.75) {
        // Highs: a glint that rises and falls over a fraction of a second.
        let glint = pow(max(0.0, sin(g.win.z * (2.0 + 2.5 * h1) + h2 * 6.2831853)), 4.0);
        return 1.0 + react * g.audio.z * 1.6 * glint;
    }
    return 1.0 + react * g.audio.x * 0.2;
}

// ---- rain, snow -----------------------------------------------------------------------

// Rain: three layers of slanted streaks falling at different speeds (far = short and slow). A
// column re-rolls whether it has a streak, and where, every time one falls past, so the pattern
// never repeats.
fn rain(pos: vec2<f32>, px: f32) -> f32 {
    var acc = 0.0;
    for (var k = 0; k < 3; k = k + 1) {
        let kf = f32(k);
        let cw = 2.6 - 0.7 * kf;                          // column width (cm)
        let period = 11.0 - 2.0 * kf;                     // vertical repeat (cm)
        let len = 6.0 - 1.5 * kf;                         // streak length (cm)
        let speed = 20.0 + 13.0 * kf;                     // cm/s
        var q = vec2<f32>(pos.x - pos.y * g.fx.z, pos.y + g.win.z * speed);
        q.x = q.x + kf * 17.3;
        let col = floor(q.x / cw);
        let ci = i32(col);
        let phase = hf(ci, 91 + k);
        let yy = (q.y + phase * period * 7.0) / period;
        let cyc = i32(floor(yy));
        let y = fract(yy) * period;
        let h = hf(ci * 131 + cyc * 7919, 311 + k);
        if (h > 0.22 + 0.6 * g.fx.y) { continue; }
        let h2 = hf(ci * 17 + cyc * 104729, 7 + k * 13);
        let xc = (0.15 + 0.7 * h2) * cw;
        let dx = abs((q.x - col * cw) - xc);
        let along = 1.0 - y / len;
        let w = max(px * 0.9, 0.035);
        let a = (1.0 - smoothstep(0.0, w, dx)) * clamp(along, 0.0, 1.0);
        acc = acc + a * (0.55 - 0.12 * kf);
    }
    return acc;
}

// Rain hitting the ground: rings that grow and fade, in three depth bands (far = small and
// dense, near = big). Each ring re-rolls its place every time it fades, so they do not repeat.
fn splash(pos: vec2<f32>, px: f32, depth: f32) -> f32 {
    var acc = 0.0;
    for (var b = 0; b < 3; b = b + 1) {
        let bf = f32(b);
        let centre = 0.2 + 0.3 * bf;
        let w = 1.0 - smoothstep(0.0, 0.18, abs(depth - centre));
        if (w <= 0.01) { continue; }
        let cs = vec2<f32>(0.55 + 0.75 * bf, 0.25 + 0.32 * bf);   // cell size (cm): far small, near big
        let q = pos / cs;
        let c = floor(q);
        let ci = vec2<i32>(i32(c.x), i32(c.y));
        let ph = hf(ci.x + 3 * b, ci.y + 4001);
        let tt = g.win.z * 1.1 + ph * 7.0;
        let cyc = i32(floor(tt));
        let phase = fract(tt);
        let h = hf(ci.x * 31 + cyc * 7919, ci.y * 17 + cyc * 104729 + 5000 * (b + 1));
        if (h > 0.16 + 0.4 * g.fx.y) { continue; }
        let jx = hf(ci.x * 3 + cyc * 13, ci.y + cyc * 5 + 6000 * (b + 1));
        let jy = hf(ci.x + cyc * 29, ci.y * 7 + cyc * 3 + 7000 * (b + 1));
        let o = (fract(q) - vec2<f32>(0.25 + 0.5 * jx, 0.3 + 0.4 * jy)) * cs;
        let r = phase * 0.42 * cs.x;
        let ring = 1.0 - smoothstep(0.0, 0.03 + 0.5 * px + 0.02 * bf, abs(length(vec2<f32>(o.x, o.y / 0.4)) - r));
        acc = acc + ring * (1.0 - phase) * (1.0 - phase) * w;
    }
    return acc;
}

// Snow: three layers of drifting flakes, near = big and fast.
fn snow(pos: vec2<f32>, px: f32) -> f32 {
    var acc = 0.0;
    for (var k = 0; k < 3; k = k + 1) {
        let kf = f32(k);
        let cell = 4.2 - 1.2 * kf;
        let speed = 6.0 + 4.0 * kf;
        let sway = sin(g.win.z * (0.6 + 0.3 * kf) + pos.y * 0.15 + kf * 2.0) * (0.8 + 0.4 * kf);
        let q = vec2<f32>(pos.x + sway + g.win.z * g.fx.z * 8.0 + kf * 31.0, pos.y + g.win.z * speed + kf * 17.0) / cell;
        let c = floor(q);
        let h = hf(i32(c.x), i32(c.y) + 211 * (k + 1));
        if (h > 0.12 + 0.5 * g.fx.y) { continue; }
        let jx = hf(i32(c.x), i32(c.y) + 777 + k);
        let jy = hf(i32(c.x) + 5, i32(c.y) + 313 + k);
        let centre = vec2<f32>(0.2 + 0.6 * jx, 0.2 + 0.6 * jy);
        let d = distance(fract(q), centre) * cell;
        let r = 0.11 - 0.025 * kf;
        acc = acc + (1.0 - smoothstep(r * 0.4, r + px, d)) * (0.95 - 0.15 * kf);
    }
    return acc;
}

// ---- sky ----------------------------------------------------------------------------

fn stars(pos: vec2<f32>, px: f32) -> vec3<f32> {
    let cell_size = 0.8;
    let c = floor(pos / cell_size);
    let h = hashf(c + vec2<f32>(3.1, 7.7));
    if (h < 0.80) { return vec3<f32>(0.0); }
    let jitter = vec2<f32>(hashf(c + vec2<f32>(11.0, 2.0)), hashf(c + vec2<f32>(5.0, 19.0)));
    let centre = (c + 0.15 + 0.7 * jitter) * cell_size;
    let size = hashf(c + vec2<f32>(23.0, 31.0));
    let r = 0.045 + 0.06 * size + select(0.0, 0.05, size > 0.93);   // a few big ones
    let dv = pos - centre;
    let d = length(dv);
    var a = 1.0 - smoothstep(r * 0.5, r + px, d);
    // The big ones get a faint cross of light.
    if (size > 0.93) {
        let cross = max(1.0 - abs(dv.x) / (r * 0.35 + px), 0.0) * max(1.0 - abs(dv.y) / (r * 4.0), 0.0)
            + max(1.0 - abs(dv.y) / (r * 0.35 + px), 0.0) * max(1.0 - abs(dv.x) / (r * 4.0), 0.0);
        a = a + 0.5 * cross;
    }
    var tw = 0.72 + 0.28 * sin(g.win.z * (1.2 + 2.0 * h) + h * 60.0);
    // High notes make some stars flash.
    tw = tw + g.audio.z * g.audio.w * 0.8 * step(0.55, fract(h * 91.7)) * (0.5 + 0.5 * sin(g.win.z * 3.0 + h * 40.0));
    // Blue-white, white, and the odd warm one.
    let k = fract(h * 37.3);
    let tint = mix(mix(vec3<f32>(0.7, 0.82, 1.0), vec3<f32>(1.0, 0.97, 0.9), smoothstep(0.3, 0.6, k)), vec3<f32>(1.0, 0.78, 0.6), smoothstep(0.85, 0.97, k));
    return tint * a * tw * smoothstep(0.8, 6.0, pos.y);
}

fn moon_layer(pos: vec2<f32>, px: f32, base: vec3<f32>) -> vec3<f32> {
    let radius = 1.5;
    let q = (pos - g.moon.xy) / radius;
    let r2 = dot(q, q);
    var col = base;
    // soft halo (negligible beyond a few radii)
    if (r2 < 100.0) {
        col = col + vec3<f32>(0.75, 0.8, 1.0) * 0.10 * exp(-sqrt(r2) * 1.6) * g.moon.z;
    }
    if (r2 >= 1.0 + 2.0 * px / radius) { return col; }
    let nz = sqrt(max(1.0 - r2, 0.0));
    let n = vec3<f32>(q.x, q.y, nz);
    // Light direction in the moon's frame: the bright limb points toward the sun on screen.
    let psi = 6.2831853 * g.moon.w;                    // elongation: 0 new, pi full
    let to_sun = g.sun.xy - g.moon.xy;
    let b = to_sun / max(length(to_sun), 1e-3);
    let l = vec3<f32>(sin(psi) * b.x, sin(psi) * b.y, -cos(psi));
    let lit = smoothstep(-0.04, 0.04, dot(n, l));
    let earthshine = 0.07;
    let tone = mix(earthshine, 1.0, lit);
    // faint maria
    let mare = 0.88 + 0.12 * vnoise(q * 3.0 + vec2<f32>(7.0, 3.0), 1000000);
    let moon_col = vec3<f32>(0.96, 0.94, 0.84) * tone * mare;
    let edge = 1.0 - smoothstep(1.0 - 2.0 * px / radius, 1.0 + 2.0 * px / radius, sqrt(r2));
    return mix(col, moon_col, edge * g.moon.z);
}

// Milky Way and stars (added to the sky), already scaled by how dark it is.
fn night_sky(pos: vec2<f32>, px: f32) -> vec3<f32> {
    let across = (pos.x * 0.55 - pos.y * 0.85) / g.dims.x * 3.0 - 0.25;
    let band = exp(-across * across * 14.0);
    let haze = vnoise(vec2<f32>(pos.x * 0.07, pos.y * 0.11), 100000) * 0.6 + vnoise(vec2<f32>(pos.x * 0.21 + 9.0, pos.y * 0.33), 100000) * 0.4;
    let milky = band * smoothstep(0.25, 0.85, haze) * smoothstep(0.0, 8.0, pos.y);
    return (mix(vec3<f32>(0.10, 0.18, 0.46), vec3<f32>(0.40, 0.22, 0.62), haze) * milky * 0.40 + stars(pos, px)) * g.params.x;
}

@fragment
fn fs(i: VsOut) -> @location(0) vec4<f32> {
    let pos = vec2<f32>(i.sky.x + i.uv.x * i.sky.z, i.sky.y - i.uv.y * i.sky.w);
    let px = max(fwidth(pos.x), 1e-4);                  // cm per pixel
    let el = pos.y * g.win.w;                           // elevation in degrees (may be negative)

    // Gradient: haze at the horizon, deep colour overhead.
    let t = pow(clamp(el / 80.0, 0.0, 1.0), 0.55);
    var col = mix(g.horizon.rgb, g.zenith.rgb, t);
    // A violet-magenta band between the glowing horizon and the deep sky at dusk.
    let mid_t = smoothstep(0.05, 0.45, t) * (1.0 - smoothstep(0.45, 0.95, t));
    col = mix(col, mix(g.zenith.rgb, g.glow.rgb, 0.5), mid_t * 0.38 * clamp(g.glow.a, 0.0, 1.0));

    // Glow around the sun and along the horizon on the sun's side.
    let dsun = distance(pos, g.sun.xy);
    let gl = g.glow.rgb;
    let gs = g.glow.a;
    col = mix(col, gl, clamp(gs * 0.75 * exp(-dsun / 13.0), 0.0, 1.0));
    let bx = (pos.x - g.sun.x) / (0.22 * g.dims.x + 8.0);
    let band = exp(-(bx * bx)) * exp(-max(el, 0.0) / 16.0);
    col = mix(col, gl, clamp(gs * 0.55 * band, 0.0, 1.0));

    // Stars, then the bodies, all behind the clouds.
    // (uniform branches: skip the work of whatever is not up)
    if (g.params.x > 0.001) {
        col = col + night_sky(pos, px);
    }
    if (g.moon.z > 0.001) {
        col = moon_layer(pos, px, col);
    }
    if (g.sun.z > 0.001) {
        let sun_r = 1.5;
        let sd = dsun / sun_r;
        let disc = (1.0 - smoothstep(1.0 - 2.0 * px / sun_r, 1.0 + 2.0 * px / sun_r, sd)) * g.sun.z;
        if (sd < 14.0) {
            col = col + g.sun_col.rgb * 0.35 * exp(-sd * 0.5) * g.sun.z;
        }
        // The disc itself is brighter than the glow around it, warm white to deep orange.
        let disc_col = clamp(mix(g.sun_col.rgb * 1.5, vec3<f32>(1.0, 0.88, 0.6), 0.5), vec3<f32>(0.0), vec3<f32>(1.0));
        col = mix(col, disc_col, disc);
    }

    // Clouds come from the low-resolution layer (premultiplied).
    let cl = textureSampleLevel(clouds, lit_s, i.uv + vec2<f32>(g.dims.w / i.sky.z, 0.0), 0.0);
    col = col * (1.0 - cl.a) + cl.rgb;

    // God rays: streaks fanning out of a low sun, thinner where cloud is thick.
    if (g.horizon.w > 0.001 && g.sun.z > 0.001) {
        let dp = pos - g.sun.xy;
        let dist = length(dp);
        let a = atan2(dp.y, dp.x) / 6.2831853 + 0.5 + g.win.z * 0.0006;
        let n1 = vnoise(vec2<f32>(a * 36.0, 1.0), 36);
        let n2 = vnoise(vec2<f32>(a * 90.0, 5.0), 90);
        let streak = smoothstep(0.38, 0.95, n1 * 0.65 + n2 * 0.35);
        let fall = exp(-dist / 48.0) / (1.0 + dist * 0.025);
        col = col + g.glow.rgb * streak * fall * g.horizon.w * g.sun.z * 0.55 * (1.0 - 0.75 * cl.a);
    }

    // Ground: the baked and lit scene on monitors that hold the horizon; a flat fill elsewhere.
    if (i.flags.x > 0.5) {
        let inf = textureSampleLevel(lit, lit_s, i.uv, 2, 0.0);
        var guv = i.uv;
        var shimmer = 1.0;
        let is_lake = inf.b > 0.05;
        var ruv = i.uv;
        if (is_lake) {
            // Lake: the baked reflection is seen through moving ripples. Irregular on purpose:
            // the noise is domain-warped, calm and rough patches drift across the water, and the
            // two layers move at different speeds, so no regular pattern ever shows.
            let t = g.win.z;
            let dyuv = (inf.b - 0.1) / 0.9 * 0.5;                   // how far below the shore
            let q = 0.2 + 0.8 * clamp(dyuv / 0.3, 0.0, 1.0);
            let warp = vnoise(vec2<f32>(i.uv.x * 9.0 + t * 0.07, i.uv.y * 45.0 - t * 0.12), 4096) - 0.5;
            let warp2 = vnoise(vec2<f32>(i.uv.x * 13.0 - t * 0.05, i.uv.y * 60.0 + t * 0.09), 4096) - 0.5;
            let rough = smoothstep(0.15, 0.85, vnoise(vec2<f32>(i.uv.x * 4.5 - t * 0.04, i.uv.y * 24.0 + t * 0.06), 4096));
            let gust = 0.55 + 0.45 * sin(t * 0.23 + i.uv.x * 3.0) * sin(t * 0.11 + 1.7);
            let w1 = vnoise(vec2<f32>(i.uv.x * 34.0 + t * 0.30 + warp * 7.0, i.uv.y * 210.0 - t * 0.55 + warp2 * 40.0), 4096);
            let w2 = vnoise(vec2<f32>(i.uv.x * 71.0 - t * 0.21 + warp2 * 9.0, i.uv.y * 330.0 + t * 0.40 - warp * 55.0), 4096);
            let amp = q * (0.30 + 1.15 * rough) * gust;
            let rip = vec2<f32>(((w1 - 0.5) * 1.6 + (w2 - 0.5) * 0.9) * 0.0032 * amp, (w2 - 0.5) * 0.0016 * amp);
            guv = i.uv + rip;
            ruv = vec2<f32>(guv.x, guv.y - 2.5 * dyuv);            // where the water mirrors
            shimmer = 0.93 + 0.14 * w2 + 0.12 * smoothstep(0.70, 0.95, w1) * (0.4 + rough);
        }
        let gl = textureSampleLevel(lit, lit_s, guv, 0, 0.0);
        col = mix(col, gl.rgb * shimmer, gl.a);
        if (is_lake) {
            // The sky as the water mirrors it: stars, the Milky Way, the moon, the sun and the clouds,
            // only where the mirrored spot is sky (not buildings or hills).
            let src = textureSampleLevel(lit, lit_s, ruv, 0, 0.0);
            // Behind a building the water still shows a little of the sky, more so farther from the
            // shore, where the ripples blur the city's reflection.
            let sky_here = mix(1.0 - src.a, 1.0, 0.55 * smoothstep(0.02, 0.18, (inf.b - 0.1) / 0.9 * 0.5));
            let open_sky = sky_here * 0.62 * smoothstep(0.0, 0.03, i.uv.y - ruv.y);
            if (open_sky > 0.001) {
                let rpos = vec2<f32>(i.sky.x + ruv.x * i.sky.z, i.sky.y - ruv.y * i.sky.w);
                let rpx = px * 1.5;
                var rc = col;
                if (g.params.x > 0.001) { rc = rc + night_sky(rpos, rpx); }
                if (g.moon.z > 0.001) { rc = moon_layer(rpos, rpx, rc); }
                if (g.sun.z > 0.001) {
                    let sd = distance(rpos, g.sun.xy) / 1.5;
                    rc = mix(rc, mix(g.sun_col.rgb * 1.5, vec3<f32>(1.0, 0.88, 0.6), 0.5), (1.0 - smoothstep(0.9, 1.4, sd)) * g.sun.z);
                }
                let rcl = textureSampleLevel(clouds, lit_s, ruv + vec2<f32>(g.dims.w / i.sky.z, 0.0), 0.0);
                rc = rc * (1.0 - rcl.a) + rcl.rgb;
                col = mix(col, rc, open_sky);
            }
        }
        // Lit windows and lamps, flickering with the music.
        let em = textureSampleLevel(lit, lit_s, i.uv, 1, 0.0);
        col = col + em.rgb * window_gain(em.a);
        // Rain hitting flat ground (not trees or buildings), sized by distance.
        if (g.fx.x > 0.5 && g.fx.x < 1.5) {
            if (inf.r > 0.99 && gl.a > 0.5 && inf.b < 0.1) {
                col = col + vec3<f32>(0.7, 0.78, 0.9) * splash(pos, px, inf.g) * (0.25 + 0.5 * inf.g);
            }
        }
        // The glow of the city rising into the sky above it (the blurred window light, sampled
        // from below).
        if (g.sun.w > 0.001 && gl.a < 0.5 && g.params.y > 0.25) {
            var up = 0.0;
            for (var k = 0; k < 4; k = k + 1) {
                up = up + textureSampleLevel(lit, lit_s, i.uv + vec2<f32>((f32(k) - 1.5) * 0.035, 0.05 + 0.06 * f32(k)), 0, 1.0).a * (0.42 - 0.09 * f32(k));
            }
            col = col + vec3<f32>(1.0, 0.62, 0.34) * up * g.sun.w * 0.34;
        }
        // Window bloom (mip 1 of the lit texture).
        col = col + textureSampleLevel(lit, lit_s, i.uv, 0, 1.0).rgb * g.sun.w * (1.0 + 0.8 * g.audio.x * g.audio.w);
    } else {
        let ground = mix(g.horizon.rgb * 0.32, g.zenith.rgb * 0.25, 0.4);
        col = mix(col, ground, 1.0 - smoothstep(-px, px, pos.y));
    }

    // Lightning lights the whole picture; falling rain and snow go in front of it.
    if (g.fx.w > 0.001) {
        col = col * (1.0 + 0.8 * g.fx.w) + vec3<f32>(0.62, 0.68, 0.95) * g.fx.w * (0.14 + 0.45 * cl.a);
    }
    if (g.fx.x > 0.5) {
        let day = 1.0 - 0.6 * g.params.y;
        if (g.fx.x < 1.5) {
            col = col + vec3<f32>(0.74, 0.8, 0.92) * rain(pos, px) * 0.42 * day;
        } else {
            col = mix(col, vec3<f32>(0.95, 0.97, 1.0), clamp(snow(pos, px), 0.0, 1.0) * (0.55 + 0.35 * day));
        }
    }

    // Break up banding.
    col = col + (hashf(i.pos.xy) - 0.5) / 255.0;
    return vec4<f32>(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

// ---- cloud layer ----------------------------------------------------------------------

// Clouds are sprites made at start-up (cloudgen.rs): what they hold is shape, not colour. Each
// texel has the surface normal (rg), a crease/occlusion value (b) and coverage (a); here they are
// lit for the current sun and sky colours. Drawn into a per-monitor layer that the main pass
// composites (and scrolls by sub-pixel amounts between redraws).

@group(2) @binding(0) var atlas: texture_2d<f32>;
@group(2) @binding(1) var atlas_s: sampler;
@group(2) @binding(2) var<uniform> mon: vec4<f32>;   // this monitor's sky rectangle: x0, y_top, w, h

struct SpriteVs {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world: vec2<f32>,
    @location(2) far: f32,
};

// Instance: a = (centre x, base y, width, height) in cm; r = atlas rectangle; b = (far, flip).
@vertex
fn vs_sprite(
    @builtin(vertex_index) vi: u32,
    @builtin(instance_index) ii: u32,
    @location(0) a: vec4<f32>,
    @location(1) r: vec4<f32>,
    @location(2) b: vec4<f32>,
) -> SpriteVs {
    var corner = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let q = corner[vi];
    let width = g.dims.x;
    // The cloud drifts left with the wind and wraps around the sky; every cloud is drawn twice,
    // the second copy one sky-width to the left, so one that crosses the seam shows on both sides.
    var cx = a.x - g.params.w;
    cx = cx - width * floor(cx / width);
    if ((ii % 2u) == 1u) { cx = cx - width; }
    let wx = cx + (q.x - 0.5) * a.z;
    let wy = a.y + (1.0 - q.y) * a.w;
    var o: SpriteVs;
    o.pos = vec4<f32>((wx - mon.x) / mon.z * 2.0 - 1.0, (wy - (mon.y - mon.w)) / mon.w * 2.0 - 1.0, 0.0, 1.0);
    let u = select(q.x, 1.0 - q.x, b.y > 0.5);
    o.uv = vec2<f32>(mix(r.x, r.z, u), mix(r.y, r.w, q.y));
    o.world = vec2<f32>(wx, wy);
    o.far = b.x;
    return o;
}

@fragment
fn fs_sprite(i: SpriteVs) -> @location(0) vec4<f32> {
    let t = textureSample(atlas, atlas_s, i.uv);
    if (t.a < 0.004) { return vec4<f32>(0.0); }
    var n = vec3<f32>(t.r * 2.0 - 1.0, t.g * 2.0 - 1.0, 0.0);
    n.z = sqrt(max(1.0 - dot(n.xy, n.xy), 0.0));
    if (g.fx.y < 0.0) { n = n; }
    let to_sun = g.sun.xy - i.world;
    let l2 = to_sun / max(length(to_sun), 8.0);                    // short near the sun: no pinch
    let l3 = normalize(vec3<f32>(l2.x, l2.y, 0.55));
    var s = dot(n, l3) * 0.5 + 0.5;
    s = s * (0.62 + 0.38 * t.b);                                   // creases stay in shadow
    // Low undersides stay in shadow; high tops catch the light.
    let h = i.world.y * g.win.w / 60.0;
    s = s - (1.0 - smoothstep(0.02, 0.4, h)) * 0.2 + smoothstep(0.3, 0.9, h) * 0.06;
    let lit = g.cloud_lit.rgb;
    let shade = g.cloud_shade.rgb;
    // A painted middle tone: the shade pulled toward the glow of the sky (pink at sunset).
    let warmth = clamp(g.glow.a * 1.2, 0.0, 1.0);
    let mid = mix(mix(shade, lit, 0.5), g.glow.rgb, 0.30 * warmth);
    // Soft cel shading: three tones joined by short ramps, plus a gradient inside each tone.
    var c = shade;
    c = mix(c, mid, smoothstep(0.30, 0.42, s));
    c = mix(c, lit, smoothstep(0.58, 0.70, s));
    c = c * (0.9 + 0.2 * s);
    // The rim of a lobe that faces the sun glows in the sun's colour.
    let rim = (1.0 - smoothstep(0.0, 0.5, t.a)) * smoothstep(0.4, 0.8, s) + (1.0 - smoothstep(0.55, 1.0, n.z)) * smoothstep(0.62, 0.9, s) * 0.5;
    c = c + mix(g.sun_col.rgb, g.glow.rgb, 0.3) * 0.38 * rim * max(g.sun.z, 0.35 * (1.0 - g.params.y));
    // Distant clouds sink into the haze; so does anything near the horizon.
    let haze = max(i.far * 0.6, 1.0 - smoothstep(0.0, 0.12, h) * 1.0 + 0.0);
    let hz = clamp(max(i.far * 0.55, 1.0 - smoothstep(0.0, 0.12, h)), 0.0, 1.0);
    c = mix(c, g.horizon.rgb, hz * 0.55);
    let alpha = t.a * (1.0 - 0.45 * hz);
    return vec4<f32>(c * alpha, alpha);
}

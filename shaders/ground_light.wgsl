// P2 lighting pass: G-buffer + sun -> lit ground (rgba, alpha 0 where the sky shows).
// Runs when the sun moves a little, not every frame. Toon ramp with soft steps, a rim light
// on silhouettes against the sky, atmospheric haze by depth band, thin outlines up close.

struct Light {
    dir: vec4<f32>,      // xyz: direction to the sun (x right, y up, z toward the viewer), w: night 0..1
    key: vec4<f32>,      // sunlit colour
    ambient: vec4<f32>,  // shaded colour
    haze: vec4<f32>,     // horizon haze
    sky: vec4<f32>,      // colour of the sky seen in glass
    misc: vec4<f32>,     // x: outline strength, y: haze strength, z: fog density, w: fraction of windows lit
    wx: vec4<f32>,       // x: wet surfaces 0..1, y: snow cover 0..1
};

@group(0) @binding(0) var g_mat: texture_2d<u32>;
@group(0) @binding(1) var g_depth: texture_2d<f32>;
@group(0) @binding(2) var g_norm: texture_2d<f32>;
@group(0) @binding(3) var g_emis: texture_2d<f32>;
@group(0) @binding(4) var<uniform> L: Light;

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    // One oversized triangle covering the target.
    let p = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

fn hex(c: u32) -> vec3<f32> {
    return vec3<f32>(f32((c >> 16u) & 255u), f32((c >> 8u) & 255u), f32(c & 255u)) / 255.0;
}

// Base colour of a material (kind << 4 | variant), authored in sRGB.
fn albedo(kind: u32, v: u32) -> vec3<f32> {
    switch kind {
        case 1u: { // mountain, far to near
            if (v == 1u) { return hex(0x8791c0u); }
            if (v == 2u) { return hex(0x7480b2u); }
            return hex(0x606c9eu);
        }
        case 2u: { if (v == 1u) { return hex(0xcbb994u); } return hex(0x77a068u); } // plain / embankment
        case 3u: { // walls
            switch v {
                case 0u: { return hex(0xeadfc8u); }
                case 1u: { return hex(0xcfd3dbu); }
                case 2u: { return hex(0xd9a98fu); }
                case 3u: { return hex(0xbac6d8u); }
                case 4u: { return hex(0xe2d9ccu); }
                default: { return hex(0xa4adbcu); }
            }
        }
        case 4u: { // roofs
            switch v {
                case 0u: { return hex(0x6f4f58u); }
                case 1u: { return hex(0x4d5a70u); }
                case 2u: { return hex(0x865f4eu); }
                default: { return hex(0x596473u); }
            }
        }
        case 5u: { return hex(0x35759fu); }  // water
        case 6u: { if (v == 1u) { return hex(0x477f4cu); } return hex(0x2c5a3bu); } // foliage
        case 7u: { if (v == 1u) { return hex(0x3d4150u); } return hex(0xcab68cu); }  // road / bridge asphalt
        case 8u: { if (v == 1u) { return hex(0x2e2a2eu); } return hex(0x4a3a30u); } // trunk / pole
        case 9u: { // hulls and ship parts
            switch v {
                case 0u: { return hex(0x8c3c3cu); }
                case 1u: { return hex(0x30496au); }
                case 2u: { return hex(0x7b7b83u); }
                case 3u: { return hex(0x303b4bu); }
                case 4u: { return hex(0xe8e2d6u); }
                default: { return hex(0xb24c3cu); }
            }
        }
        case 10u: { // steel, wood, antennas
            if (v == 1u) { return hex(0x7e7566u); }
            if (v == 2u) { return hex(0x8c9099u); }
            return hex(0x676c74u);
        }
        case 11u: { if (v == 1u) { return hex(0x4c7c58u); } return hex(0x2b4b3bu); } // hills (foreground darkest)
        case 12u: { return hex(0x9a9aa2u); } // lamp (off)
        default: { return vec3<f32>(1.0, 0.0, 1.0); }
    }
}

fn load_mat(p: vec2<i32>, dims: vec2<i32>) -> u32 {
    if (p.x < 0 || p.y < 0 || p.x >= dims.x || p.y >= dims.y) { return 0u; }
    return textureLoad(g_mat, p, 0).r;
}

fn load_depth(p: vec2<i32>, dims: vec2<i32>) -> f32 {
    let q = clamp(p, vec2<i32>(0), dims - vec2<i32>(1));
    return textureLoad(g_depth, q, 0).r;
}

// Colour of a lit window: mostly warm, some white, a few cool; each with its own brightness.
fn window_color(id: f32) -> vec3<f32> {
    let h = fract(id * 13.71 + 0.31);
    let warm = vec3<f32>(1.0, 0.78, 0.42);
    let white = vec3<f32>(1.0, 0.93, 0.78);
    let cool = vec3<f32>(0.72, 0.86, 1.0);
    var c = mix(warm, white, smoothstep(0.35, 0.7, h));
    c = mix(c, cool, smoothstep(0.88, 0.98, h));
    return c * (0.65 + 0.35 * fract(id * 5.17 + 0.6));
}

const LAMP_COLOR: vec3<f32> = vec3<f32>(1.0, 0.8, 0.46);

fn hash_i(p: vec2<i32>) -> f32 {
    var h = u32(p.x) * 374761393u + u32(p.y) * 668265263u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    return f32((h ^ (h >> 16u)) & 65535u) / 65535.0;
}

// Smooth value noise for the puddles.
fn vn(p: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash_i(i), hash_i(i + vec2<i32>(1, 0)), u.x), mix(hash_i(i + vec2<i32>(0, 1)), hash_i(i + vec2<i32>(1, 1)), u.x), u.y);
}

// Light given off by the window at `p` (0 where there is none or it is off).
fn window_emit(p: vec2<i32>, dims: vec2<i32>) -> vec3<f32> {
    let m = load_mat(p, dims);
    if ((m >> 4u) == 12u) {
        return LAMP_COLOR * (0.55 + 0.45 * load_depth(p, dims)) * smoothstep(0.02, 0.3, L.misc.w);
    }
    if ((m >> 4u) != 3u) { return vec3<f32>(0.0); }
    let em = textureLoad(g_emis, p, 0).rg;
    if (em.x < 0.1 || em.y >= L.misc.w) { return vec3<f32>(0.0); }
    return window_color(em.y) * em.x * (0.45 + 0.55 * load_depth(p, dims));
}

// Haze amount of a surface: 0 clear .. 1 fully in the haze.
fn fog_of(kind: u32, depth: f32) -> f32 {
    var fog = clamp(pow(clamp(1.0 - depth, 0.0, 1.0), mix(1.35, 0.4, L.misc.z)) * (L.misc.y + 0.9 * L.misc.z), 0.0, 1.0);
    if (kind == 5u) { fog = fog * mix(0.6, 1.0, L.misc.z); } // the sea stays readable out to the horizon
    return fog;
}

// Light the window or lamp at `p` adds on top of the lit ground (premultiplied; alpha = id used
// by the sky pass to flicker windows with the music). Lamps have a fixed id.
fn emit_at(p: vec2<i32>, dims: vec2<i32>) -> vec4<f32> {
    let m = load_mat(p, dims);
    let kind = m >> 4u;
    if (kind == 12u) {
        let depth = load_depth(p, dims);
        let on = smoothstep(0.02, 0.3, L.misc.w);
        return vec4<f32>(LAMP_COLOR * (0.9 + 0.2 * depth) * 0.95 * on * (1.0 - 0.5 * fog_of(kind, depth)), 0.05);
    }
    if (kind != 3u) { return vec4<f32>(0.0); }
    let em = textureLoad(g_emis, p, 0).rg;
    if (em.x < 0.1 || em.y >= L.misc.w) { return vec4<f32>(0.0); }
    let depth = load_depth(p, dims);
    let c = window_color(em.y) * (0.9 + 0.2 * depth) * clamp(em.x, 0.0, 1.0) * 0.92 * (1.0 - 0.5 * fog_of(kind, depth));
    return vec4<f32>(c, max(em.y, 0.02));
}

// Shades one pixel. Returns rgb and coverage (0 = sky).
fn shade_core(p: vec2<i32>, dims: vec2<i32>) -> vec4<f32> {
    let m = load_mat(p, dims);
    if (m == 0u) { return vec4<f32>(0.0); }
    let kind = m >> 4u;
    let variant = m & 15u;
    let depth = load_depth(p, dims);
    let ne = textureLoad(g_norm, p, 0).rg * 2.0 - 1.0;
    let n = vec3<f32>(ne.x, ne.y, sqrt(max(1.0 - dot(ne, ne), 0.0)));
    let em = textureLoad(g_emis, p, 0).rg;

    var base = albedo(kind, variant);
    // Near grass: light and dark blades, and a scatter of small flowers (3 px blocks at 1080p).
    if ((kind == 11u || kind == 2u) && depth > 0.5) {
        let near = smoothstep(0.5, 0.9, depth);
        let sc = max(1.0, f32(dims.y) / 1080.0);
        let q = vec2<f32>(p) / sc;
        let blade = vn(vec2<f32>(q.x * 0.9, q.y * 0.28)) * 0.6 + vn(vec2<f32>(q.x * 2.3, q.y * 0.7)) * 0.4;
        base = base * (0.84 + 0.34 * mix(0.5, blade, near));
        let blk = vec2<i32>(floor(q / 3.0));
        if (hash_i(blk) > 0.9975 - 0.004 * near) {
            let k = hash_i(blk + vec2<i32>(7, 13));
            var flower = vec3<f32>(0.9, 0.82, 1.0);
            if (k < 0.4) { flower = vec3<f32>(1.0, 0.6, 0.78); } else if (k < 0.7) { flower = vec3<f32>(1.0, 0.9, 0.5); }
            base = mix(base, flower, 0.9);
        }
    }
    // Panes: glass reflecting the sky, a little darker than the wall.
    if (kind == 3u && em.x > 0.5) {
        base = mix(base * 0.62, L.sky.rgb * 0.85, 0.55);
    }

    // Weather on the surfaces: snow settles on roofs, ground and treetops, rain darkens them.
    let up = clamp(ne.y, 0.0, 1.0);
    var snowy = 0.0;
    switch kind {
        case 4u: { snowy = 0.95; }                                   // roofs
        case 2u, 11u: { snowy = 0.8 + 0.2 * up; }                  // plain, hills
        case 1u: { snowy = smoothstep(0.1, 0.7, up) * 0.8; }         // mountains: slopes facing up
        case 6u: { snowy = 0.6; }                                    // foliage
        case 7u: { snowy = 0.7; }                                   // road
        case 10u: { snowy = 0.35; }
        default: { }
    }
    snowy = snowy * L.wx.y;
    base = mix(base, vec3<f32>(0.93, 0.95, 1.0), snowy);
    let wet = L.wx.x;
    if (kind != 5u) {
        base = base * (1.0 - 0.28 * wet);
    }

    // Wrapped lambert, then a toon ramp with soft steps.
    let d = dot(n, normalize(L.dir.xyz)) * 0.5 + 0.5;
    let t1 = smoothstep(0.36, 0.42, d);
    let t2 = smoothstep(0.62, 0.68, d);
    let lit = 0.55 * t1 + 0.45 * t2;
    var col = base * mix(L.ambient.rgb, L.key.rgb, lit);
    col = mix(col, col * 1.3 + vec3<f32>(0.05), snowy); // snow is bright even under a grey sky

    // Water takes the sky's colour near the horizon and is darker nearby.
    if (kind == 5u) {
        col = mix(col, L.sky.rgb, 0.35);
        // Long horizontal glints on the water, brighter toward the horizon.
        let sh = vn(vec2<f32>(f32(p.x) / f32(dims.y) * 4.0, f32(p.y) / f32(dims.y) * 90.0));
        col = col + L.key.rgb * 0.18 * smoothstep(0.62, 0.8, sh) * (0.35 + 0.65 * (1.0 - depth)) * (1.0 - L.dir.w);
    }

    // Atmospheric perspective: far things sink into the haze and lose saturation.
    // Fog also reaches the near ground: the falloff flattens as it thickens.
    let fog = fog_of(kind, depth);
    // Wet roads, ground and water throw back a bit of the sky.
    if (wet > 0.0 && (kind == 7u || kind == 2u || kind == 5u || kind == 4u || kind == 11u)) {
        col = mix(col, L.sky.rgb * (0.55 + 0.4 * depth), 0.22 * wet * (1.0 - 0.5 * snowy));
    }
    // Puddles on near ground once it has been raining a while: patches that mirror the sky.
    if (wet > 0.5 && snowy < 0.2 && depth > 0.55 && (kind == 7u || kind == 2u || kind == 11u)) {
        let q = vec2<f32>(f32(p.x) / f32(dims.y) * 9.0, f32(p.y) / f32(dims.y) * 26.0);
        let pud = smoothstep(0.60, 0.66, vn(q) * 0.65 + vn(q * 2.3 + vec2<f32>(5.0, 9.0)) * 0.35)
            * smoothstep(0.5, 0.9, wet) * smoothstep(0.55, 0.75, depth);
        col = mix(col, L.sky.rgb * 0.95 + vec3<f32>(0.03), 0.65 * pud);
    }
    let luma = dot(col, vec3<f32>(0.2126, 0.7152, 0.0722));
    col = mix(col, vec3<f32>(luma), fog * 0.35);
    col = mix(col, L.haze.rgb, fog);
    // Outline: a thin dark line where a nearer surface meets something farther or different.
    // Outlines keep the same share of the screen height on every monitor (2 px at 4K).
    let ow = max(1, i32(round(f32(dims.y) / 1100.0)));
    var edge = false;
    var sky_side = false;
    let sun2 = normalize(vec2<f32>(L.dir.x, -L.dir.y) + vec2<f32>(1e-4, 0.0));
    let off = array<vec2<i32>, 4>(vec2<i32>(1, 0), vec2<i32>(-1, 0), vec2<i32>(0, 1), vec2<i32>(0, -1));
    for (var k = 0; k < 4; k = k + 1) {
        let q = p + off[k] * ow;
        let mq = load_mat(q, dims);
        if (mq == 0u) {
            edge = true;
            if (dot(vec2<f32>(off[k]), sun2) > 0.3) { sky_side = true; }
        } else {
            let dq = load_depth(q, dims);
            if (abs(dq - depth) > 0.02 && depth > dq) { edge = true; }
            else if ((mq >> 4u) != kind && depth >= dq) { edge = true; }
        }
    }
    if (edge) {
        let strength = smoothstep(0.30, 0.90, depth) * L.misc.x;
        col = col * (1.0 - strength);
    }
    // Rim light: silhouettes against the sky on the sun's side catch the key colour.
    if (sky_side) {
        let back = clamp(-L.dir.z, 0.0, 1.0) * clamp(L.dir.y * 3.0 + 1.0, 0.0, 1.0);
        col = col + L.key.rgb * 0.55 * back * (0.4 + 0.6 * depth);
    }
    return vec4<f32>(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

// What the lake shows at source pixel `q` (above the shore): the lit scene, its window light, or
// the sky where there is nothing.
fn reflected(q: vec2<i32>, dims: vec2<i32>, axis: f32) -> vec3<f32> {
    let m = load_mat(q, dims);
    if (m == 0u) {
        let up = clamp((axis - f32(q.y)) / f32(dims.y), 0.0, 1.0);
        return mix(L.haze.rgb, L.sky.rgb, smoothstep(0.0, 0.55, up));
    }
    return shade_core(q, dims).rgb + emit_at(q, dims).rgb * 0.9;
}

// The lake in front of the city: the picture above the far shore, mirrored, smeared a little
// downward and bent sideways by ripples; clearer near the shore, murkier close to the viewer.
fn lake_reflect(p: vec2<i32>, dims: vec2<i32>, base: vec3<f32>) -> vec3<f32> {
    let h = f32(dims.y);
    let axis = L.wx.z * h;
    let dy = f32(p.y) - axis;
    if (dy < 0.0) { return base; }
    let px = h / 1080.0;
    let rip = 0.0; // the ripples are animated in the sky pass
    var acc = vec3<f32>(0.0);
    for (var k = 0; k < 3; k = k + 1) {
        let sy = axis - dy * 1.5 - f32(k) * 3.0 * px;
        acc = acc + reflected(vec2<i32>(i32(f32(p.x) + rip), i32(sy)), dims, axis);
    }
    let refl = acc / 3.0;
    let f = mix(0.80, 0.40, smoothstep(0.0, 0.22, dy / h));
    return mix(base, refl, f);
}

fn shade(p: vec2<i32>, dims: vec2<i32>) -> vec4<f32> {
    var c = shade_core(p, dims);
    let m = load_mat(p, dims);
    if (m == (5u << 4u | 1u) && L.wx.z > 0.0 && c.a > 0.5) {
        c = vec4<f32>(lake_reflect(p, dims, c.rgb), c.a);
    }
    return c;
}

struct LitOut {
    @location(0) lit: vec4<f32>,
    @location(1) emis: vec4<f32>,
    @location(2) info: vec4<f32>,
};

// What the surface is, for effects drawn later: r = flat ground rain can splash on (ground, road,
// hills, water; not trees, buildings, sky), g = depth.
fn info_at(p: vec2<i32>, dims: vec2<i32>) -> vec4<f32> {
    let kind = load_mat(p, dims) >> 4u;
    let flat_ground = kind == 2u || kind == 7u || kind == 11u || kind == 5u;
    // b: lake water, 0.1 at the far shore growing with the distance below it (0.5 of the picture
    // height = 1.0): the sky pass ripples the water and mirrors the sky about the shore.
    var lake = 0.0;
    if (L.wx.z > 0.0 && load_mat(p, dims) == (5u << 4u | 1u)) {
        lake = 0.1 + 0.9 * clamp((f32(p.y) - L.wx.z * f32(dims.y)) / (0.5 * f32(dims.y)), 0.0, 1.0);
    }
    return vec4<f32>(select(0.0, 1.0, flat_ground), load_depth(p, dims), lake, 1.0);
}

@fragment
fn fs(@builtin(position) frag: vec4<f32>) -> LitOut {
    let p = vec2<i32>(frag.xy);
    let dims = vec2<i32>(textureDimensions(g_mat));
    return LitOut(lit_color(frag), emit_at(p, dims), info_at(p, dims));
}

fn lit_color(frag: vec4<f32>) -> vec4<f32> {
    let dims = vec2<i32>(textureDimensions(g_mat));
    let p = vec2<i32>(frag.xy);
    // Pixels on a boundary are averaged over their 3x3 neighbourhood: cheap anti-aliasing for
    // the integer G-buffer, and soft coverage against the sky.
    let m0 = load_mat(p, dims);
    let d0 = load_depth(p, dims);
    var boundary = false;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let q = p + vec2<i32>(x, y);
            if (load_mat(q, dims) != m0 || abs(load_depth(q, dims) - d0) > 0.02) { boundary = true; }
        }
    }
    if (!boundary) {
        return shade(p, dims);
    }
    var acc = vec3<f32>(0.0);
    var cov = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let s = shade(p + vec2<i32>(x, y), dims);
            acc = acc + s.rgb * s.a;
            cov = cov + s.a;
        }
    }
    if (cov < 0.001) { return vec4<f32>(0.0); }
    return vec4<f32>(acc / cov, cov / 9.0);
}

// Window glow (bloom), half size into mip 1 of the lit texture: a tight halo and a wide one.
@fragment
fn fs_glow(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(g_mat));
    let c = vec2<i32>(frag.xy) * 2 + vec2<i32>(1);
    // A tight halo only: the average light around this point minus a floor, so a few scattered
    // windows do not wash a whole facade grey (that reads as blur, not as glow).
    var near = vec3<f32>(0.0);
    var wn = 0.0;
    for (var y = -3; y <= 3; y = y + 1) {
        for (var x = -3; x <= 3; x = x + 1) {
            let w = exp(-f32(x * x + y * y) * 0.5);
            wn = wn + w;
            near = near + window_emit(c + vec2<i32>(x, y) * 2, dims) * w;
        }
    }
    let g = max(near / wn - vec3<f32>(0.10), vec3<f32>(0.0)) * 0.65;
    // Alpha: a wide, smooth average of the light (stride 6, 5x5 taps), for the glow of the city
    // that rises into the sky; the colour of it is chosen in the sky pass.
    var wide = 0.0;
    var ww = 0.0;
    // Dense taps (every 5 px, 9x9) so the window pattern averages out instead of aliasing.
    for (var y = -4; y <= 4; y = y + 1) {
        for (var x = -4; x <= 4; x = x + 1) {
            let w = exp(-f32(x * x + y * y) * 0.09);
            ww = ww + w;
            let e = window_emit(c + vec2<i32>(x, y) * 5, dims);
            wide = wide + dot(e, vec3<f32>(0.33)) * w;
        }
    }
    return vec4<f32>(min(g, vec3<f32>(0.85)), clamp(wide / ww * 2.2, 0.0, 1.0));
}

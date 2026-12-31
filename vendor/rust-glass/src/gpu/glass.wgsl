// The glass material. One draw covers shadow, lens, face, edge and glow.
//
// Optics: the surface is flat in the middle and curves down near its outline.
// A ray through the curved part is bent towards the middle, so pixels near the
// edge show the backdrop from further inside (compressed, and mirrored right at
// the rim). `inner_*` controls that bend. `outer_*` adds a thin opposite ring
// that pulls in light from outside the shape, `pinch` a wide opposite zone
// further in, as in a drop with a raised shoulder. Red bends more than blue.

struct Glass {
    bounds: vec4f,
    clip: vec4f,
    // x: 0 bends equally in all directions, 1 only sideways.
    // y: 0 disperses evenly, 1 only in the corners. z: darkness. w: tint follow.
    tint: vec4f,
    shape_start: u32,
    shape_count: u32,
    mask: u32,
    fuse: f32,

    inner_amount: f32,
    inner_height: f32,
    outer_amount: f32,
    outer_height: f32,

    dispersion: f32,
    blur: f32,          // radius in pixels
    magnify: f32,
    opacity: f32,

    face_lo: f32,       // brightness black turns into
    face_hi: f32,       // brightness white turns into
    saturation: f32,
    light_bend: f32,    // extra rotation of the light, radians

    rim: f32,
    rim_width: f32,
    dark_edge: f32,
    light_spill: f32,

    inner_glow: f32,
    inner_shadow: f32,
    brightness: f32,           // even brightening, press feedback
    rim_base: f32,      // part of the rim that does not depend on the light

    pinch: f32,         // outward bend in the middle of the curved part
    pinch_width: f32,
    origin: vec2f,      // center of magnification

    shadow: f32,
    shadow_radius: f32,
    shadow_y: f32,
    shadow_tint: f32,

    glow_pos: vec2f,    // where a press lights the glass
    glow: f32,
    glow_radius: f32,

    edge_sides: f32,    // 1: the dark line follows the left and right edges
    face_slope: f32,    // how fast brightness rises from face_lo
    across: f32,        // part of the dispersion that runs along the outline
    shadow_hollow: f32, // 1: only the edge casts the shadow, also inside

    // The inside of the body that is drawn at half resolution, in pixels.
    // Empty (zero size) when the whole element is drawn here.
    interior: vec4f,

    haze: f32,          // share of the wide blur over the sharp backdrop
    haze_radius: f32,
    pad: vec2f,
};

struct GShape {
    center: vec2f,
    half: vec2f,
    radius: vec2f,
    power: f32,
    corners: u32,
    tint: vec4f,
    // Shares of the blend, the refraction and the shadow of the element.
    fuse: f32,
    refraction: f32,
    shadow: f32,
    brightness: f32,
    glow_pos: vec2f,    // where a press lights the shape
    glow: f32,
    pad: f32,
};

// How far from the middle the haze is looked up and how far each lookup is
// blurred, as shares of its radius. The renderer captures as much around the
// glass, see `glass_reach`.
const HAZE_STEP: f32 = 0.6;
const HAZE_BLUR: f32 = 0.8;

@group(0) @binding(3) var<storage, read> glasses: array<Glass>;
@group(0) @binding(4) var<storage, read> gshapes: array<GShape>;
@group(1) @binding(0) var backdrop: texture_2d<f32>;

struct VOut {
    @builtin(position) pos: vec4f,
    @location(0) p: vec2f,
    @location(1) @interpolate(flat) i: u32,
};

// Ten vertices: a quad over the element, or, when its inside is drawn at
// half resolution, a strip around that inside so it is not drawn twice.
@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let g = glasses[ii];
    let lo = max(g.bounds.xy, g.clip.xy);
    let hi = min(g.bounds.zw, g.clip.zw);
    var o: VOut;
    if (g.interior.z > g.interior.x) {
        // Corners in turn, top left, top right, bottom right, bottom left,
        // each outside then inside, back to the first.
        let k = (vi / 2u) % 4u;
        let c = vec2f(f32(k == 1u || k == 2u), f32(k >= 2u));
        if (vi % 2u == 0u) {
            o.p = mix(lo, hi, c);
        } else {
            o.p = mix(g.interior.xy, g.interior.zw, c);
        }
    } else {
        o.p = mix(lo, hi, quad_corner(min(vi, 3u)));
    }
    o.pos = to_ndc(o.p);
    o.i = ii;
    return o;
}

struct Field {
    d: f32,
    n: vec2f,
    tint: vec4f,
    half: f32,
    // How fast `d` changes, 1 away from blends. Where two outlines that face
    // each other blend it falls to 0 half way between them.
    slope: f32,
    refraction: f32,
    shadow: f32,
    brightness: f32,
    glow: vec3f,        // position and strength
};

// Union of the group's shapes with a smooth minimum, so nearby shapes merge
// like drops of liquid. The blend is widest where the outlines face each
// other and falls to a plain union where they face the same way, so two
// shapes bridge across the gap between them and keep the rest of their
// outline: a narrow liquid neck instead of a swelling of both shapes. Each
// shape has a share of the blend, and two blend as far as both take part.
fn union_k(k: f32, na: vec2f, nb: vec2f) -> f32 {
    return max(k * clamp(0.5 - 0.5 * dot(na, nb), 0.0, 1.0), 0.001);
}

fn field(start: u32, count: u32, k: f32, p: vec2f) -> Field {
    let s0 = gshapes[start];
    let f0 = sd_squircle(p - s0.center, s0.half, s0.radius, s0.power, s0.corners);
    var f: Field;
    f.d = f0.x;
    f.n = f0.yz;
    f.tint = s0.tint;
    f.half = min(s0.half.x, s0.half.y);
    f.refraction = s0.refraction;
    f.shadow = s0.shadow;
    f.brightness = s0.brightness;
    f.glow = vec3f(s0.glow_pos, s0.glow);
    var share = s0.fuse;
    for (var i = 1u; i < count; i++) {
        let s = gshapes[start + i];
        let b = sd_squircle(p - s.center, s.half, s.radius, s.power, s.corners);
        let kk = union_k(k * min(share, s.fuse), f.n, b.yz);
        let t = clamp(0.5 + 0.5 * (b.x - f.d) / kk, 0.0, 1.0);
        f.n = mix(b.yz, f.n, t);
        f.tint = mix(s.tint, f.tint, t);
        f.half = mix(min(s.half.x, s.half.y), f.half, t);
        f.refraction = mix(s.refraction, f.refraction, t);
        f.shadow = mix(s.shadow, f.shadow, t);
        f.brightness = mix(s.brightness, f.brightness, t);
        f.glow = mix(vec3f(s.glow_pos, s.glow), f.glow, t);
        share = mix(s.fuse, share, t);
        f.d = mix(b.x, f.d, t) - kk * t * (1.0 - t);
    }
    f.slope = 1.0;
    if (count > 1u) {
        // The mix of the normals is the gradient of the blended distance.
        f.slope = min(length(f.n), 1.0);
    }
    f.n = f.n / max(length(f.n), 1e-4);
    return f;
}

fn field_d(start: u32, count: u32, k: f32, p: vec2f) -> f32 {
    let s0 = gshapes[start];
    let f0 = sd_squircle(p - s0.center, s0.half, s0.radius, s0.power, s0.corners);
    var d = f0.x;
    var n = f0.yz;
    var share = s0.fuse;
    for (var i = 1u; i < count; i++) {
        let s = gshapes[start + i];
        let b = sd_squircle(p - s.center, s.half, s.radius, s.power, s.corners);
        let kk = union_k(k * min(share, s.fuse), n, b.yz);
        let t = clamp(0.5 + 0.5 * (b.x - d) / kk, 0.0, 1.0);
        n = mix(b.yz, n, t);
        share = mix(s.fuse, share, t);
        d = mix(b.x, d, t) - kk * t * (1.0 - t);
    }
    return d;
}

// Profile of a quarter circle bevel: 1 at the rim, falling steeply to 0 at the
// end of the curved part.
fn bevel(t: f32) -> f32 {
    let u = 1.0 - clamp(t, 0.0, 1.0);
    return 1.0 - sqrt(max(1.0 - u * u, 0.0));
}

// Displacement along the outward normal at `depth` pixels below the outline.
// `inner` is how far the edge bends inwards, and `w` widens the curved part
// for one color.
fn lens(g: Glass, inner: f32, depth: f32, side: f32, w: f32) -> f32 {
    let wide = clamp(1.0 + 1.5 * w, 0.4, 3.0);
    var d = g.outer_amount * bevel(depth / max(g.outer_height, 0.5))
        - inner * mix(1.0, side, g.tint.x) * bevel(depth / max(g.inner_height * wide, 0.5));
    if (g.pinch > 0.0) {
        // It sets in right at the outline and runs out smoothly inside.
        let t = clamp(depth / max(g.pinch_width, 1.0), 0.0, 1.0);
        let h = sin(3.14159265 * t);
        d += g.pinch * (1.0 + 0.3 * w) * mix(1.0, 1.0 - side, g.tint.x) * h * select(h, 1.0, t < 0.5);
    }
    return d;
}

fn gauss(x: f32) -> f32 {
    return exp(-x * x);
}

fn bicubic(uv: vec2f, lod: f32) -> vec3f {
    let dim = vec2f(textureDimensions(backdrop, i32(lod)));
    let x = uv * dim - 0.5;
    let f = fract(x);
    let i = floor(x);
    let w0 = (1.0 - f) * (1.0 - f) * (1.0 - f) / 6.0;
    let w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
    let w3 = f * f * f / 6.0;
    let w2 = 1.0 - w0 - w1 - w3;
    let g0 = w0 + w1;
    let g1 = w2 + w3;
    let h0 = (i - 0.5 + w1 / g0) / dim;
    let h1 = (i + 1.5 + w3 / g1) / dim;
    let a = textureSampleLevel(backdrop, samp, vec2f(h0.x, h0.y), lod).rgb;
    let b = textureSampleLevel(backdrop, samp, vec2f(h1.x, h0.y), lod).rgb;
    let c = textureSampleLevel(backdrop, samp, vec2f(h0.x, h1.y), lod).rgb;
    let d = textureSampleLevel(backdrop, samp, vec2f(h1.x, h1.y), lod).rgb;
    return mix(mix(d, c, g0.x), mix(b, a, g0.x), g0.y);
}

// Backdrop at pixel `p`, blurred with a radius of about `r` pixels.
fn sample_bg(p: vec2f, r: f32) -> vec3f {
    let q = clamp(p, vec2f(0.5), G.size - 0.5);
    let uv = q / G.tex_size;
    if (r < 0.35) {
        return textureSampleLevel(backdrop, samp, uv, 0.0).rgb;
    }
    let lod = clamp(log2(1.0 + r * 0.75), 0.0, 5.0);
    if (G.quality > 1.5) {
        return textureSampleLevel(backdrop, samp, uv, lod).rgb;
    }
    let l0 = floor(lod);
    let a = bicubic(uv, l0);
    if (lod - l0 < 0.02) {
        return a;
    }
    var first = a;
    if (l0 < 0.5) {
        first = textureSampleLevel(backdrop, samp, uv, 0.0).rgb;
    }
    return mix(first, bicubic(uv, min(l0 + 1.0, 5.0)), lod - l0);
}

// Cheaper version for very soft lookups: one level only.
fn sample_wide(p: vec2f, r: f32) -> vec3f {
    let q = clamp(p, vec2f(0.5), G.size - 0.5);
    let lod = clamp(round(log2(1.0 + r * 0.75)), 0.0, 5.0);
    if (G.quality > 1.5) {
        return textureSampleLevel(backdrop, samp, q / G.tex_size, lod).rgb;
    }
    return bicubic(q / G.tex_size, lod);
}

// The haze: four lookups around `p` spread further than the last blur level.
fn sample_haze(p: vec2f, r: f32) -> vec3f {
    let e = r * HAZE_STEP;
    return 0.25 * (sample_wide(p + vec2f(e, 0.0), r * HAZE_BLUR)
        + sample_wide(p - vec2f(e, 0.0), r * HAZE_BLUR)
        + sample_wide(p + vec2f(0.0, e), r * HAZE_BLUR)
        + sample_wide(p - vec2f(0.0, e), r * HAZE_BLUR));
}

// Brightness of the glass over a backdrop of brightness `l`: it rises from
// `lo` at the given slope and flattens out towards `hi`, or steepens towards
// it when the slope is less than the range needs.
fn tone(l: f32, lo: f32, hi: f32, slope: f32) -> f32 {
    let range = max(hi - lo, 0.001);
    if (slope < range) {
        return lo + slope * l + (range - slope) * l * l;
    }
    let s = slope;
    let r = s / range;
    return lo + s * l / pow(1.0 + (r * r * r - 1.0) * l * l * l, 1.0 / 3.0);
}

// Adds the color `chroma`, which has no brightness of its own, to the gray
// `l`. A channel that does not fit is cut off and the others keep their
// strength, as on iOS 27.
fn colored(l: f32, chroma: vec3f) -> vec3f {
    return clamp(vec3f(l) + chroma, vec3f(0.0), vec3f(1.0));
}

fn vibrance(c: vec3f, s: f32) -> vec3f {
    return max(mix(vec3f(luma(c)), c, s), vec3f(0.0));
}

// The inside of large blurred glass is smooth, so it is shaded at half
// resolution into its own texture and scaled up. The full size draw then only
// covers the edge around it.
@vertex
fn vs_half(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let g = glasses[ii];
    // Two pixels more than the inside, for the filter that scales it up.
    let r = g.interior + vec4f(-2.0, -2.0, 2.0, 2.0);
    var o: VOut;
    o.p = mix(r.xy, r.zw, quad_corner(vi));
    o.pos = to_ndc(o.p);
    o.i = ii;
    return o;
}

@fragment
fn fs_half(in: VOut) -> @location(0) vec4f {
    return shade(glasses[in.i], in.p);
}

@fragment
fn fs(in: VOut) -> @location(0) vec4f {
    let g = glasses[in.i];
    let p = in.p;
    return shade(g, p) * mask_coverage(g.mask, p) * clip_coverage(g.clip, p);
}

// The glass at pixel `p`, premultiplied, before masks and clip.
// Shadow cast by the edge alone, at the distance `ds` from the outline of the
// shadow. It is a soft ring just inside that outline, a little stronger on
// dark glass. Measured on the slider thumb of iOS 27.
fn hollow_shadow(g: Glass, ds: f32) -> f32 {
    let x = (ds + 0.2 * g.shadow_radius) / max(0.44 * g.shadow_radius, 1.0);
    return exp(-0.5 * x * x) * (1.0 + 0.6 * g.tint.z);
}

// Shade inside the outline of glass with the dark line around it, a soft ring
// that lies lower than the glass: it starts below the top edge, runs down the
// sides and leaves the bottom clear. Measured on bars, buttons, menus and the
// held tab selection of iOS 27, all over white or light gray.
fn inner_ring(g: Glass, p: vec2f) -> f32 {
    let ds = field_d(g.shape_start, g.shape_count, g.fuse, p - vec2f(0.0, 7.2 * G.ppp));
    let x = (ds / G.ppp + 3.0) / 5.2;
    return exp(-0.5 * x * x);
}

fn shade(g: Glass, p: vec2f) -> vec4f {
    let f = field(g.shape_start, g.shape_count, g.fuse, p);
    let inner = g.inner_amount * f.refraction;
    let shadow = g.shadow * f.shadow;
    let d = f.d;
    let n = f.n;
    let cov = edge_aa(d);

    // Shadow, under the glass and tinted by the light that passed through it.
    var under = vec4f(0.0);
    var ring = 0.0;
    if ((cov < 1.0 || g.shadow_hollow > 0.0) && shadow > 0.001) {
        let ds = field_d(g.shape_start, g.shape_count, g.fuse, p - vec2f(0.0, g.shadow_y));
        ring = hollow_shadow(g, ds) * g.shadow_hollow;
        let full = 1.0 / (1.0 + exp(ds / (g.shadow_radius * 0.38)));
        let soft = full * (1.0 - g.shadow_hollow) + ring;
        let contact = exp(-max(d, 0.0) / (1.2 * G.ppp)) * min(g.dark_edge, 0.3) * 0.30 * (1.0 - g.shadow_hollow) * (1.0 - g.edge_sides);
        let a = clamp(shadow * soft + contact * g.opacity, 0.0, 1.0);
        var rgb = vec3f(0.0);
        if (g.shadow_tint > 0.0 && a > 0.004 && G.quality < 1.5) {
            // Light that crossed the body: from the middle, widely spread.
            let q = p - n * (max(d, 0.0) + f.half * 0.95);
            let spread_px = max(f.half * 1.6, 10.0 * G.ppp);
            let bg = vibrance(sample_wide(mix(q, g.origin, 0.55), spread_px), 2.4);
            rgb = min(bg * bg * 1.05, vec3f(1.0)) * g.shadow_tint;
        }
        under = vec4f(rgb * a, a);
    }
    // The dark line of iOS 27, just outside the outline. It takes a fixed
    // amount of light from what is behind it: most on the left and right, a
    // third at the top and bottom of light glass, none there on dark glass.
    if (cov < 1.0 && g.edge_sides > 0.0 && g.dark_edge > 0.0) {
        // Two of the three pixels of a point. On coarser screens it keeps a
        // whole pixel, or it would fade away between two of them.
        let line = exp(-pow(max(d, 0.0) / max(0.55 * G.ppp, 1.0), 2.6));
        let sides = mix(0.35 * (1.0 - g.tint.z), 1.0, n.x * n.x);
        let amount = g.dark_edge * mix(0.50, 0.19, g.tint.z) * sides * line * g.opacity * g.edge_sides;
        if (amount > 0.002) {
            // The backdrop is only there below the glass, so it is read a
            // little inside.
            let behind = sample_bg(p - n * (max(d, 0.0) + 2.0 * G.ppp), 2.0);
            let k = min(amount / max(luma(behind), 0.02), 0.95);
            under = vec4f(under.rgb * (1.0 - k), 1.0 - (1.0 - under.a) * (1.0 - k));
        }
    }

    var out = under;
    if (cov > 0.0) {
        // The blended distance grows more slowly than the real one inside a
        // neck, and its direction flips in the middle. Divided by its slope
        // it is the real distance to first order, so the bend runs out before
        // the direction flips.
        let inside = -d / max(f.slope, 0.02);
        let depth = max(inside, 0.0);
        let op = g.opacity;

        // Virtual light in element space.
        let cb = cos(g.light_bend);
        let sb = sin(g.light_bend);
        let light = vec2f(G.light.x * cb - G.light.y * sb, G.light.x * sb + G.light.y * cb);
        let facing = dot(n, light);
        let near = max(facing, 0.0);
        let far = max(-facing, 0.0);

        // Lens. Dispersion flips on the far side, where light leaves the body.
        let even = mix(1.0, -0.55, smoothstep(0.0, 0.5, far));
        let dispersion = g.dispersion * even * (1.0 - g.tint.y) * (1.0 - g.across);
        let corner = g.dispersion * 2.0 * n.x * n.y * g.tint.y;
        let base = g.origin + (p - g.origin) / max(g.magnify, 0.05);
        let side = n.x * n.x * n.x * n.x;
        let shift = lens(g, inner, depth, side, 0.0);
        // How much of the strip from outside the body, which the pinch pulls
        // in, shows here.
        var strip = 0.0;
        if (g.pinch > 0.0) {
            strip = mix(1.0, 1.0 - side, g.tint.x) * (1.0 - smoothstep(0.5, 0.8, depth / max(g.pinch_width, 1.0)));
        }
        // Colors that part along the outline instead of along the bend, as far
        // apart at the outline as where the pinch is strongest.
        let turn = max(abs(shift), g.pinch * strip);
        let across = vec2f(-n.y, n.x) * g.dispersion * g.across * turn;
        let apart = abs(across.x) + abs(across.y);
        // How many backdrop pixels one screen pixel covers along the normal.
        // Near the rim this grows quickly, so those pixels are supersampled.
        let foot = abs(1.0 - lens(g, inner, depth + 0.5, side, 0.0) + lens(g, inner, max(depth - 0.5, 0.0), side, 0.0));
        // The rim of real glass stays clearer than its body.
        var blur = g.blur * mix(0.45, 1.0, smoothstep(0.0, max(g.inner_height, 1.0), depth));

        var c: vec3f;
        let spread = abs(shift * dispersion) + apart + abs(corner) * 4.0 * step(depth, max(g.pinch_width, g.inner_height));
        if (blur < 3.0 && (spread > 0.35 || foot > 1.3) && G.quality < 1.5) {
            var sum = vec3f(0.0);
            var wsum = vec3f(0.0);
            let rr = max(select(blur, 0.0, blur < 1.2), min(foot * 0.09, 2.0));
            // Wide rainbows need more steps to stay smooth: one for every
            // pixel and a half they spread over, in powers of two.
            var steps = select(8, 16, abs(corner) > 0.1);
            let most = select(64, 16, G.quality > 0.5);
            let wide = (abs(shift * dispersion) + apart) * 1.34;
            while (f32(steps) < wide && steps < most) {
                steps *= 2;
            }
            for (var i = 0; i < steps; i++) {
                let t = (f32(i) + 0.5) / f32(steps);
                // Wavelength and sub pixel depth run through different orders.
                let sub = (f32((i * 5 + 2) % steps) + 0.5) / f32(steps) - 0.5;
                // Colors that stay together share their samples.
                let hues = max(vec3f(1.0) - abs(vec3f(t) - vec3f(0.0, 0.5, 1.0)) * 1.9, vec3f(0.0));
                let w = select(vec3f(1.0), hues, spread > 0.01);
                let hue = 1.0 - 2.0 * t;
                let k = lens(g, inner, max(depth + sub, 0.0), side, corner * hue) * (1.0 + dispersion * hue) - sub;
                sum += sample_bg(base + n * k + across * hue, rr) * w;
                wsum += w;
            }
            c = sum / wsum;
        } else {
            blur = max(blur, min((foot - 1.0) * 0.4, 6.0));
            if (spread > 0.35 && G.quality < 1.5) {
                c.r = sample_bg(base + n * shift * (1.0 + dispersion) + across, blur).r;
                c.g = sample_bg(base + n * shift, blur).g;
                c.b = sample_bg(base + n * shift * (1.0 - dispersion) - across, blur).b;
            } else {
                c = sample_bg(base + n * shift, blur);
            }
        }

        // The haze over the sharp picture. It is too soft to show the bend and
        // only follows it a little.
        if (g.haze > 0.0) {
            c = mix(c, sample_haze(base + n * shift * 0.25, g.haze_radius), g.haze);
        }

        // Light from the wider surroundings spills onto the edge.
        if (g.light_spill > 0.0 && G.quality < 1.5) {
            let e = g.light_spill * (1.0 - 0.5 * g.tint.z) * exp(-depth / max(g.inner_height * 0.8, 1.0));
            if (e > 0.008) {
                let q = p + n * (g.inner_height * 0.8 + 6.0 * G.ppp);
                c = mix(c, vibrance(sample_wide(q, 14.0 * G.ppp), 1.5), e);
            }
        }

        // Face: only the brightness is remapped, so color passes through at
        // full strength. Then the tint.
        let lum = luma(c);
        let face = colored(tone(lum, g.face_lo, g.face_hi, g.face_slope), (c - vec3f(lum)) * g.saturation);
        c = mix(c, face, op);

        let ta = f.tint.a * op;
        if (ta > 0.0) {
            // Colored glass keeps its hue but follows the brightness behind it.
            let toned = f.tint.rgb * (0.86 + 0.26 * lum) + vec3f(0.05 * lum);
            c = mix(c, mix(f.tint.rgb, toned, g.tint.a), ta);
        }

        // Directional light. The near side gets a soft shade, the far side the
        // light that was focused through the body.
        let body = max(min(f.half * 0.95, 34.0 * G.ppp), 1.0);
        let e = 1.0 - smoothstep(0.0, body, depth);
        var shaded = e * e * near * (1.0 - strip) * (1.0 - g.edge_sides);
        if (g.inner_shadow * g.edge_sides > 0.001) {
            shaded += inner_ring(g, p) * g.edge_sides;
        }
        c = c * (1.0 - g.inner_shadow * shaded * op);
        c = mix(c, vec3f(1.0), g.inner_glow * e * e * far * op * (1.0 - g.edge_sides));

        // The hollow shadow of clear glass, seen through the glass itself.
        c *= 1.0 - shadow * ring * op;

        // Dark line just inside the outline, on glass without the line around
        // it, then the specular rim on top. Both are soft profiles of the
        // signed distance, so they stay even around corners. The rim is where
        // rays turn the most, so the dark line takes the color of the whole
        // body behind it.
        let sd = inside;
        let edge = gauss(max(sd - 0.18 * G.ppp, 0.0) / max(0.40 * G.ppp, 0.7)) * (1.0 - g.edge_sides);
        if (edge > 0.01 && g.dark_edge > 0.0) {
            let q = mix(p - n * f.half, g.origin, 0.8);
            let line_c = vibrance(sample_wide(q, max(f.half * 0.85, 6.0 * G.ppp)), 10.0) * 0.5;
            // It fades on the side away from the light.
            let by_light = 1.0 - 0.92 * smoothstep(0.1, 0.8, far);
            c = mix(c, line_c, g.dark_edge * edge * op * by_light);
        }
        // The specular rim: a fine line right on the outline.
        let line = gauss(sd / max(g.rim_width, 0.9));
        let halo = exp(-depth / max(2.0 * G.ppp, 0.8)) * min(g.inner_glow * 2.4, 0.6) * smoothstep(0.0, 0.5, far);
        let dir = min((1.0 - 0.9 * g.dark_edge) * pow(near, 1.6) + pow(far, 1.2), 1.0);
        let by_light = (g.rim_base + (1.0 - g.rim_base) * dir) * line + dir * halo;
        // With the dark line on the sides, the light sits evenly on the top
        // and bottom edges and reaches a little into the body.
        let level = n.y * n.y;
        let by_level = level * (line + g.inner_glow * exp(-depth / max(2.7 * G.ppp, 1.0)));
        let rim_rgb = mix(vec3f(1.0), min(vibrance(c, 1.4) * 1.5 + 0.15, vec3f(1.0)), 0.25);
        c = mix(c, rim_rgb, clamp(g.rim * by_light * (1.0 - g.edge_sides), 0.0, 1.0) * op);
        // The even light adds up with the glass and keeps its color.
        let added = g.rim * by_level * mix(0.33, 0.72, g.tint.z) * g.edge_sides * op;
        c = min(c + vec3f(added), vec3f(1.0));

        c = mix(c, vec3f(1.0), f.brightness * op);

        // Press light: an exposure, strongest at the touch, with a part that
        // covers the whole glass. Fitted to iOS 27 Weather within 4 of 255.
        if (f.glow.z > 0.001) {
            let q = (p - f.glow.xy) / max(g.glow_radius, 1.0);
            let w = f.glow.z * (0.27 + 0.73 * exp(-dot(q, q) * 1.6));
            let lit = (1.0 + w) * (c + 0.42 * w * (c - vec3f(luma(c))));
            // Glass with a color of its own keeps it.
            let pale = mix(c, vec3f(1.0), 0.25 * w);
            c = mix(c, clamp(mix(lit, pale, f.tint.a), vec3f(0.0), vec3f(1.0)), op);
        }

        let fade = smoothstep(0.0, 0.25, op);
        let a = cov * fade;
        out = vec4f(clamp(c, vec3f(0.0), vec3f(1.0)) * a, a) + under * (1.0 - a);
    }

    return out;
}

// Everything that is not glass: fills, strokes, shadows, text, icons, images.

struct Shape {
    rect: vec4f,
    uv: vec4f,          // texture coords, or gradient direction in xy
    color: vec4f,
    color2: vec4f,
    radius: vec2f,
    stroke: f32,
    soft: f32,
    clip: vec4f,
    kind: u32,
    mask: u32,
    power: f32,
    corners: u32,
};

@group(0) @binding(3) var<storage, read> shapes: array<Shape>;
@group(1) @binding(0) var glyphs: texture_2d<f32>;
@group(1) @binding(1) var sprites: texture_2d<f32>;
@group(2) @binding(0) var image: texture_2d<f32>;

const RRECT: u32 = 0u;
const GLYPH: u32 = 1u;
const SPRITE: u32 = 2u;
const IMAGE: u32 = 3u;
const ARC: u32 = 4u;
const LINE: u32 = 5u;
// The inside of glass drawn at half resolution: premultiplied, scaled up.
const HALF: u32 = 6u;

struct VOut {
    @builtin(position) pos: vec4f,
    @location(0) p: vec2f,
    @location(1) t: vec2f,
    @location(2) @interpolate(flat) i: u32,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    return corner(ii, quad_corner(vi));
}

fn corner(ii: u32, c: vec2f) -> VOut {
    let s = shapes[ii];
    var lo = s.rect.xy;
    var hi = s.rect.zw;
    if (s.kind == LINE) {
        let r = s.stroke + 1.0;
        lo = min(s.rect.xy, s.rect.zw) - r;
        hi = max(s.rect.xy, s.rect.zw) + r;
    } else if (s.kind == RRECT || s.kind == ARC || (s.kind == GLYPH && s.soft > 0.0)) {
        let e = s.soft * 2.5 + 1.0;
        lo -= e;
        hi += e;
    }
    var o: VOut;
    o.p = mix(lo, hi, c);
    o.t = mix(s.uv.xy, s.uv.zw, c);
    if (s.kind == GLYPH) {
        // A blurred glyph covers more than its cell; the texture coordinates
        // follow the position past the edges of the cell.
        let size = max(s.rect.zw - s.rect.xy, vec2f(1e-3));
        o.t = s.uv.xy + (o.p - s.rect.xy) / size * (s.uv.zw - s.uv.xy);
    }
    o.pos = to_ndc(o.p);
    o.i = ii;
    return o;
}

// Large shapes are drawn in two parts. The middle is covered fully, by the
// shape and by every mask over it, so it needs only the color. The renderer
// adds it as a shape of its own right after the whole one, see `solid_part`.
struct FlatOut {
    @builtin(position) pos: vec4f,
    @location(0) t: vec2f,
    @location(1) @interpolate(flat) color: vec4f,
    @location(2) @interpolate(flat) lod: f32,
};

@vertex
fn vs_flat(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> FlatOut {
    let s = shapes[ii];
    let c = quad_corner(vi);
    var o: FlatOut;
    o.pos = to_ndc(mix(s.rect.xy, s.rect.zw, c));
    o.t = mix(s.uv.xy, s.uv.zw, c);
    o.color = s.color;
    o.lod = -1.0;
    if (s.kind == IMAGE) {
        let whole = shapes[ii - 1u];
        o.lod = image_lod(whole.uv, whole.rect.zw - whole.rect.xy);
    }
    return o;
}

@fragment
fn fs_flat(in: FlatOut) -> @location(0) vec4f {
    var color = in.color;
    if (in.lod >= 0.0) {
        color *= textureSampleLevel(image, samp, in.t, in.lod);
    }
    return vec4f(color.rgb * color.a, color.a);
}

// The rest: a strip around the middle.
@vertex
fn vs_ring(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let k = (vi / 2u) % 4u;
    var c = vec2f(f32(k == 1u || k == 2u), f32(k >= 2u));
    let whole = shapes[ii - 1u];
    let hole = shapes[ii].rect;
    if (vi % 2u == 0u) {
        return corner(ii - 1u, c);
    }
    var o: VOut;
    o.p = mix(hole.xy, hole.zw, c);
    o.t = mix(whole.uv.xy, whole.uv.zw, (o.p - whole.rect.xy) / (whole.rect.zw - whole.rect.xy));
    o.pos = to_ndc(o.p);
    o.i = ii - 1u;
    return o;
}

// The level of the image that has about one texel per pixel.
fn image_lod(uv: vec4f, size: vec2f) -> f32 {
    let texels = abs(uv.zw - uv.xy) * vec2f(textureDimensions(image));
    let ratio = texels / max(size, vec2f(1.0));
    return max(log2(max(max(ratio.x, ratio.y), 0.001)), 0.0);
}

// Coverage of a glyph blurred by a gaussian of `soft` pixels: 7 by 7 taps
// two thirds of a sigma apart, read only inside the glyph's own cell of the
// atlas so neighbours never bleed in.
fn blurred_glyph(s: Shape, t: vec2f) -> f32 {
    let size = max(s.rect.zw - s.rect.xy, vec2f(1e-3));
    let per_px = (s.uv.zw - s.uv.xy) / size;
    let step = s.soft * 0.67;
    var sum = 0.0;
    var total = 0.0;
    for (var j = -3; j <= 3; j++) {
        for (var i = -3; i <= 3; i++) {
            let o = vec2f(f32(i), f32(j)) * step;
            let w = exp(-dot(o, o) / (2.0 * s.soft * s.soft));
            let q = t + o * per_px;
            let inside = all(q >= s.uv.xy) && all(q <= s.uv.zw);
            if (inside) {
                sum += w * textureSampleLevel(glyphs, samp, q, 0.0).r;
            }
            total += w;
        }
    }
    return sum / total;
}

@fragment
fn fs(in: VOut) -> @location(0) vec4f {
    let s = shapes[in.i];
    let p = in.p;
    var cov = 1.0;
    var color = s.color;
    let center = (s.rect.xy + s.rect.zw) * 0.5;
    let half = (s.rect.zw - s.rect.xy) * 0.5;

    if (s.kind == HALF) {
        let t = textureSampleLevel(image, samp, in.t, 0.0);
        return t * clip_coverage(s.clip, p) * mask_coverage(s.mask, p);
    }
    if (s.kind == GLYPH) {
        if (s.soft > 0.0) {
            cov = blurred_glyph(s, in.t);
        } else {
            cov = textureSampleLevel(glyphs, samp, in.t, 0.0).r;
        }
    } else if (s.kind == SPRITE) {
        let t = textureSampleLevel(sprites, samp, in.t, 0.0);
        color = vec4f(t.rgb / max(t.a, 1e-4), t.a * s.color.a);
    } else if (s.kind == LINE) {
        let a = s.rect.xy;
        let ab = s.rect.zw - a;
        let h = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-5), 0.0, 1.0);
        let d = length(p - a - ab * h) - s.stroke;
        cov = edge_aa(d);
    } else if (s.kind == ARC) {
        // radius.x = start angle, radius.y = sweep, round caps
        let q = p - center;
        let rr = min(half.x, half.y) - s.stroke;
        var ang = atan2(q.y, q.x) - s.radius.x;
        ang = ang - floor(ang / 6.2831853) * 6.2831853;
        var d: f32;
        if (ang <= s.radius.y) {
            d = abs(length(q) - rr) - s.stroke;
        } else {
            let e0 = vec2f(cos(s.radius.x), sin(s.radius.x)) * rr;
            let e = s.radius.x + s.radius.y;
            let e1 = vec2f(cos(e), sin(e)) * rr;
            d = min(length(q - e0), length(q - e1)) - s.stroke;
        }
        cov = edge_aa(d);
        // The round cap before the start keeps the start color.
        var at = clamp(ang / max(s.radius.y, 1e-3), 0.0, 1.0);
        if (ang > s.radius.y && 6.2831853 - ang < ang - s.radius.y) {
            at = 0.0;
        }
        color = mix(s.color, s.color2, at);
    } else {
        let d = sd_squircle(p - center, half, s.radius, s.power, s.corners).x;
        if (s.stroke > 0.0) {
            cov = edge_aa(abs(d + s.stroke * 0.5) - s.stroke * 0.5);
        } else if (s.soft > 0.0) {
            cov = 1.0 / (1.0 + exp(d / (s.soft * 0.42)));
        } else {
            cov = edge_aa(d);
        }
        if (s.kind == IMAGE) {
            let t = textureSampleLevel(image, samp, in.t, image_lod(s.uv, half * 2.0));
            color = vec4f(t.rgb * s.color.rgb, t.a * s.color.a);
        } else {
            let t = clamp(dot((p - s.rect.xy) / max(half * 2.0, vec2f(1.0)), s.uv.xy), 0.0, 1.0);
            color = mix(s.color, s.color2, t);
        }
    }

    let a = color.a * cov * clip_coverage(s.clip, p) * mask_coverage(s.mask, p);
    return vec4f(color.rgb * a, a);
}

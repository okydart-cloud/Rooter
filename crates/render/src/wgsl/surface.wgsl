// Surfaces made of triangles.

struct Surface {
    @builtin(position) clip: vec4<f32>,
    @location(0) at: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // The place in the object, for relief that stays on it.
    @location(2) own: vec3<f32>,
    // Linear, and how much it covers.
    @location(3) paint: vec4<f32>,
    // Where it was in the picture before.
    @location(4) was: vec4<f32>,
    @location(5) uv: vec2<f32>,
    // Material, flags, object.
    @location(6) @interpolate(flat) what: vec3<u32>,
    @location(7) before: vec3<f32>,
    @location(8) normal_before: vec3<f32>,
}

@vertex
fn surface_vs(
    @builtin(instance_index) i: u32,
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec2<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) slot: vec2<u32>,
    @location(4) paint: vec4<f32>,
    @location(5) pos_before: vec3<f32>,
) -> Surface {
    let o = objects[i];
    let at = o.world * vec4(pos, 1.0);
    var out: Surface;
    out.clip = g.matrix * at;
    out.at = at.xyz;
    out.own = pos;
    let n = mat3x3(o.normal[0].xyz, o.normal[1].xyz, o.normal[2].xyz);
    out.normal = n * unfold(normal);
    out.paint = vec4(decode(paint.rgb), paint.a);
    out.before = at.xyz;
    out.normal_before = out.normal;
    if (g.flow.y > 0.5) {
        out.before = (o.before * vec4(pos_before, 1.0)).xyz;
        out.normal_before = (o.before * vec4(unfold(normal), 0.0)).xyz;
    }
    out.was = was_at(out.before);
    out.uv = uv;
    out.what = vec3(slots[o.info.x + min(slot.x, max(o.info.y, 1u) - 1u)], slot.y | (o.info.z << 1u), i);
    return out;
}

@vertex
fn shadow_vs(@builtin(instance_index) i: u32, @location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> {
    // The high byte says which map is drawn.
    return g.layers[i >> 24u].matrix * (objects[i & 0xffffffu].world * vec4(pos, 1.0));
}

fn mix_bits(p: vec3<i32>) -> vec3<f32> {
    var v = bitcast<vec3<u32>>(p) * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return vec3<f32>(v >> vec3(8u)) / 8388608.0 - 1.0;
}

// The slope of gradient noise.
fn noise_slope(p: vec3<f32>) -> vec3<f32> {
    let i = vec3<i32>(floor(p));
    let w = fract(p);
    let u = w * w * w * (w * (w * 6.0 - 15.0) + 10.0);
    let du = 30.0 * w * w * (w * (w - 2.0) + 1.0);
    let ga = mix_bits(i);
    let gb = mix_bits(i + vec3(1, 0, 0));
    let gc = mix_bits(i + vec3(0, 1, 0));
    let gd = mix_bits(i + vec3(1, 1, 0));
    let ge = mix_bits(i + vec3(0, 0, 1));
    let gf = mix_bits(i + vec3(1, 0, 1));
    let gg = mix_bits(i + vec3(0, 1, 1));
    let gh = mix_bits(i + vec3(1, 1, 1));
    let va = dot(ga, w);
    let vb = dot(gb, w - vec3(1.0, 0.0, 0.0));
    let vc = dot(gc, w - vec3(0.0, 1.0, 0.0));
    let vd = dot(gd, w - vec3(1.0, 1.0, 0.0));
    let ve = dot(ge, w - vec3(0.0, 0.0, 1.0));
    let vf = dot(gf, w - vec3(1.0, 0.0, 1.0));
    let vg = dot(gg, w - vec3(0.0, 1.0, 1.0));
    let vh = dot(gh, w - vec3(1.0, 1.0, 1.0));
    let xy = va - vb - vc + vd;
    let yz = va - vc - ve + vg;
    let zx = va - vb - ve + vf;
    let all = -va + vb + vc - vd + ve - vf - vg + vh;
    return ga + u.x * (gb - ga) + u.y * (gc - ga) + u.z * (ge - ga)
        + u.x * u.y * (ga - gb - gc + gd) + u.y * u.z * (ga - gc - ge + gg) + u.z * u.x * (ga - gb - ge + gf)
        + (-ga + gb + gc - gd + ge - gf - gg + gh) * u.x * u.y * u.z
        + du * (vec3(vb, vc, ve) - va + u.yzx * vec3(xy, yz, zx) + u.zxy * vec3(zx, xy, yz) + u.yzx * u.zxy * all);
}

fn sample_pbr(idx: i32, uv: vec2<f32>, ddx_uv: vec2<f32>, ddy_uv: vec2<f32>) -> vec4<f32> {
    // Flip V: UV [0,0] is lower-left, image row 0 is top. Explicit gradients keep uniformity valid anywhere!
    let tuv = vec2(uv.x, 1.0 - uv.y);
    return textureSampleGrad(tex_array, tex_sampler, tuv, max(idx, 0), vec2(ddx_uv.x, -ddx_uv.y), vec2(ddy_uv.x, -ddy_uv.y));
}

fn screen_hash(p: vec2<f32>, seed: f32) -> f32 {
    return fract(52.9829189 * fract(dot(floor(p) + seed * 137.0, vec2(0.06711056, 0.00583715))));
}

// Screen-space cotangent frame (Christian Schuler) using precomputed uniform derivatives.
fn apply_normal_map(
    n: vec3<f32>,
    dp1: vec3<f32>,
    dp2: vec3<f32>,
    duv1: vec2<f32>,
    duv2: vec2<f32>,
    map_rgb: vec3<f32>,
    strength: f32,
) -> vec3<f32> {
    let dp2perp = cross(dp2, n);
    let dp1perp = cross(n, dp1);
    let t = dp2perp * duv1.x + dp1perp * duv2.x;
    let b = dp2perp * duv1.y + dp1perp * duv2.y;
    let invmax = inverseSqrt(max(dot(t, t), dot(b, b)) + 1e-12);
    let tn = (map_rgb * 2.0 - 1.0) * vec3(strength, strength, 1.0);
    return normalize(t * (invmax * tn.x) + b * (invmax * tn.y) + n * max(tn.z, 0.05));
}

@fragment
fn solid_fs(in: Surface, @builtin(front_facing) facing: bool) -> @location(0) vec4<f32> {
    let m = materials[in.what.x];
    let uv = in.uv * m.uv_xform.xy + m.uv_xform.zw;
    let ddx_uv = dpdx(uv);
    let ddy_uv = dpdy(uv);
    let front = facing != ((in.what.y & 16u) != 0u);
    var n = normalize(in.normal);
    if (!front) { n = -n; }
    var base = m.color.rgb;
    if (m.maps0.x >= 0) {
        let tex = sample_pbr(m.maps0.x, uv, ddx_uv, ddy_uv);
        let tc = select(tex.rgb, decode(tex.rgb), (m.maps1.w & 1) != 0);
        base *= tc;
    }
    var c = encode(solid(n, mix(base, in.paint.rgb, in.paint.a)) + m.emission.rgb * 0.25);
    // The inside of a surface is reddish, so holes and flipped faces are seen.
    if (!front) { c = mix(c, vec3(0.55, 0.20, 0.22), 0.45); }
    if ((in.what.y & 3u) == 3u) { c = mix(c, CHOSEN, 0.38); }
    return vec4(c, 1.0);
}

@fragment
fn found_fs(in: Surface, @builtin(front_facing) facing: bool) -> Found {
    let m = materials[in.what.x];
    let uv = in.uv * m.uv_xform.xy + m.uv_xform.zw;
    // Compute all derivatives in strictly uniform control flow before any branch or discard!
    let ddx_uv = dpdx(uv);
    let ddy_uv = dpdy(uv);
    let dp1 = dpdx(in.at);
    let dp2 = dpdy(in.at);
    let grain = in.own * m.relief.xyz;
    let coarse = length(fwidth(grain));
    let was_w_fw = fwidth(in.was.w);

    let front = facing != ((in.what.y & 16u) != 0u);
    let side = select(-1.0, 1.0, front);
    let n = normalize(in.normal) * side;

    var base = m.color.rgb;
    var alpha = m.extra.x;
    if (m.maps0.x >= 0) {
        let tex = sample_pbr(m.maps0.x, uv, ddx_uv, ddy_uv);
        let tc = select(tex.rgb, decode(tex.rgb), (m.maps1.w & 1) != 0);
        base *= tc;
        alpha *= tex.a;
    }
    if (m.maps1.y >= 0) {
        alpha *= sample_pbr(m.maps1.y, uv, ddx_uv, ddy_uv).r;
    }

    // Stochastic hashed alpha transparency & glass Fresnel transmission!
    let h_rnd = screen_hash(in.clip.xy, g.chance.z);
    if (alpha < 0.999 && h_rnd > alpha) {
        discard;
    }
    let transmission = m.coat.z;
    if (transmission > 0.01) {
        let v = to_eye(in.at);
        let ior = max(m.coat.w, 1.01);
        let f0_g = pow((ior - 1.0) / (ior + 1.0), 2.0);
        let nv = max(dot(n, v), 0.0);
        let fres = f0_g + (1.0 - f0_g) * pow(1.0 - nv, 5.0);
        let keep_prob = clamp(mix(1.0, fres * 0.85 + 0.18, transmission), 0.12, 1.0);
        if (h_rnd > keep_prob) {
            discard;
        }
    }

    let color = mix(base, in.paint.rgb, in.paint.a);
    var rough = m.emission.a;
    if (m.maps0.z >= 0) {
        rough *= sample_pbr(m.maps0.z, uv, ddx_uv, ddy_uv).r;
    }
    var metal = m.color.a;
    if (m.maps0.w >= 0) {
        metal *= sample_pbr(m.maps0.w, uv, ddx_uv, ddy_uv).r;
    }
    var ao = 1.0;
    if (m.maps1.x >= 0) {
        ao = sample_pbr(m.maps1.x, uv, ddx_uv, ddy_uv).r;
    }
    var emissive = m.emission.rgb;
    if (m.maps1.z >= 0) {
        let et = sample_pbr(m.maps1.z, uv, ddx_uv, ddy_uv);
        emissive *= decode(et.rgb);
    }

    var fine = n;
    if (m.maps0.y >= 0 && m.relief.w > 0.0) {
        let nm = sample_pbr(m.maps0.y, uv, ddx_uv, ddy_uv).rgb;
        fine = apply_normal_map(n, dp1, dp2, ddx_uv, ddy_uv, nm, m.relief.w);
        if (dot(fine, to_eye(in.at)) < 0.02) { fine = n; }
    }
    if (m.soft.z > 0.0 && coarse < 1.6) {
        let o = objects[in.what.z];
        var slope = noise_slope(grain) + noise_slope(grain * 2.13 + 11.0) * 0.7;
        slope = mat3x3(normalize(o.normal[0].xyz), normalize(o.normal[1].xyz), normalize(o.normal[2].xyz)) * slope;
        let deep = m.soft.z * 0.35 * clamp(1.6 - coarse, 0.0, 1.0);
        fine = normalize(fine - (slope - fine * dot(slope, fine)) * deep);
        if (dot(fine, to_eye(in.at)) < 0.02) { fine = n; }
    }
    var was = in.was;
    was.w -= min(was.w * 0.0015 + was_w_fw * 3.0, was.w * 0.03);
    if (g.flow.y > 0.5 && turned_up(in.at, in.before, n, in.normal_before * side)) { was.z = 0.0; }
    var out: Found;
    out.light = vec4(emissive, 1.0);
    out.moved = moved_by(in.clip, was, clamp(1.0 - rough * 3.0, 0.0, 1.0));
    out.what = to_light_ao(n, fine, color, rough, metal, ao, in.what.x, in.clip);
    if ((in.what.y & 3u) == 3u) { out.what.w |= TO_CHOOSE; }
    return out;
}

@group(1) @binding(0) var what_image: texture_2d<u32>;
@group(1) @binding(1) var what_depth: texture_depth_2d;

fn place_of(at: vec2<i32>, z: f32) -> vec3<f32> {
    let uv = (vec2<f32>(at) + 0.5 - g.chance.xy) / g.size.xy;
    let p = g.inverse * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, z, 1.0);
    return p.xyz / p.w;
}

// Fast stochastic Screen-Space Contact AO (4 rotated horizon taps per pass -> smooth across 96 passes!).
fn contact_ao(at: vec2<i32>, z: f32, p: vec3<f32>, n: vec3<f32>) -> f32 {
    let top = vec2<i32>(textureDimensions(what_image)) - 1;
    let ang0 = screen_hash(vec2<f32>(at), g.chance.z) * 6.2831853;
    let dist_eye = max(length(g.eye.xyz - p), 0.25);
    let px_radius = clamp(0.16 / (dist_eye * max(g.low.w, 1e-4)), 3.0, 28.0);
    var occ = 0.0;
    for (var i = 0; i < 4; i++) {
        let a = ang0 + f32(i) * 1.5707963;
        let rad = px_radius * (0.35 + 0.65 * fract(f32(i) * 0.381966 + g.chance.z));
        let off = vec2<i32>(round(vec2(cos(a), sin(a)) * rad));
        let c = clamp(at + off, vec2(0), top);
        let cz = textureLoad(what_depth, c, 0);
        if (cz > 0.0 && cz > z) {
            let q = place_of(c, cz) - p;
            let d = length(q);
            if (d > 0.002 && d < 0.24) {
                let nd = dot(n, q / d);
                occ += max(nd - 0.12, 0.0) * (1.0 - d / 0.24);
            }
        }
    }
    return clamp(1.0 - occ * 0.36, 0.32, 1.0);
}

// The light on what was found in a pixel.
@fragment
fn light_fs(in: Screen) -> @location(0) vec4<f32> {
    let at = vec2<i32>(in.clip.xy);
    let what = textureLoad(what_image, at, 0);
    if ((what.w & TO_LIGHT) == 0u) { discard; }
    let z = textureLoad(what_depth, at, 0);
    let m = materials[what.w & 0xffffu];
    let base = unpack4x8unorm(what.z);
    var s: Spot;
    s.at = place_of(at, z);
    s.v = to_eye(s.at);
    s.n = unfold(unpack2x16snorm(what.x));
    s.fine = unfold(unpack2x16snorm(what.y));
    s.base = base.rgb * base.rgb;
    s.rough = clamp(base.a, 0.03, 1.0);
    s.metal = f32((what.w >> 16u) & 0xffu) / 255.0;
    s.soft = m.soft.x * (1.0 - s.metal);
    s.radius = m.soft.y;
    s.coat = m.coat.x;
    s.coat_rough = clamp(m.coat.y, 0.02, 1.0);
    s.transmission = m.coat.z;
    s.ior = max(m.coat.w, 1.01);
    let tex_ao = f32((what.w >> 26u) & 0x3fu) / 63.0;
    s.ao = tex_ao * contact_ao(at, z, s.at, s.n);
    if (s.soft > 0.0) {
        let flat = g.scatter.xyz - s.n * dot(s.n, g.scatter.xyz);
        s.spread[0] = flat / max(length(flat), 1e-4);
        s.spread[1] = cross(s.n, s.spread[0]);
        let top = vec2<i32>(textureDimensions(what_image)) - 1;
        var p: mat2x3<f32>;
        var q: mat2x3<f32>;
        for (var k = 0; k < 2; k++) {
            let step = vec2(1 - k, k);
            let a = max(at - step, vec2(0));
            let b = min(at + step, top);
            let za = textureLoad(what_depth, a, 0);
            let zb = textureLoad(what_depth, b, 0);
            let first = abs(za - z) < abs(zb - z);
            let c = select(b, a, first);
            let sign = select(1.0, -1.0, first);
            p[k] = (place_of(c, select(zb, za, first)) - s.at) * sign;
            q[k] = (unfold(unpack2x16snorm(textureLoad(what_image, c, 0).x)) - s.n) * sign;
        }
        let xx = dot(p[0], p[0]);
        let xy = dot(p[0], p[1]);
        let yy = dot(p[1], p[1]);
        let det = xx * yy - xy * xy;
        if (det > 1e-24 && det > xx * yy * 1e-4) {
            for (var k = 0; k < 2; k++) {
                let u = dot(s.spread[k], p[0]);
                let w = dot(s.spread[k], p[1]);
                let turn = (q[0] * (yy * u - xy * w) + q[1] * (xx * w - xy * u)) / det;
                s.turn[k] = turn * min(1.0, 0.8 / max(length(turn) * s.radius, 1e-6));
            }
        }
    }
    var c = light_surface(s);
    if ((what.w & TO_CHOOSE) != 0u) { c = mix(c, CHOSEN, 0.38); }
    return vec4(clamp(c, vec3(-30.0), vec3(30.0)), 0.0);
}

// Selected objects as a mask, from which the outline is made.
struct Mask {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) value: f32,
}

@vertex
fn mask_vs(@builtin(instance_index) i: u32, @location(0) pos: vec3<f32>) -> Mask {
    var out: Mask;
    out.clip = g.matrix * (objects[i].world * vec4(pos, 1.0));
    out.value = select(0.5, 1.0, (objects[i].info.z & 4u) != 0u);
    return out;
}

@fragment
fn mask_fs(in: Mask) -> @location(0) vec4<f32> {
    return vec4(in.value, 0.0, 0.0, 1.0);
}

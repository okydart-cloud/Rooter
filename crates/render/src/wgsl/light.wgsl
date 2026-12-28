// Lamps, their shadows, and the light from all around.

@group(2) @binding(0) var shadow_maps: texture_depth_2d_array;
@group(2) @binding(1) var shadow_sampler: sampler_comparison;
// The surroundings as a mirror sees them, each level for a rougher one.
@group(2) @binding(2) var around_image: texture_2d<f32>;
// The light that comes together from all of them, for each way a surface can face.
@group(2) @binding(3) var even_image: texture_2d<f32>;
@group(2) @binding(4) var around_sampler: sampler;

fn around_at(d: vec3<f32>) -> vec2<f32> {
    return vec2(0.5 - atan2(d.y, d.x) / (2.0 * PI) + g.sky.z, acos(clamp(d.z, -1.0, 1.0)) / PI);
}

fn mirrored(d: vec3<f32>, rough: f32) -> vec3<f32> {
    let level = rough * f32(textureNumLevels(around_image) - 1u);
    return textureSampleLevel(around_image, around_sampler, around_at(d), level).rgb;
}

fn ambient(n: vec3<f32>) -> vec3<f32> {
    return textureSampleLevel(even_image, around_sampler, around_at(n), 0.0).rgb;
}

struct InMap { uv: vec2<f32>, depth: f32, inside: bool }

fn in_map(k: u32, at: vec3<f32>) -> InMap {
    let p = g.layers[k].matrix * vec4(at, 1.0);
    let q = p.xyz / max(p.w, 1e-6);
    var out: InMap;
    out.uv = vec2(q.x * 0.5 + 0.5, 0.5 - q.y * 0.5);
    out.depth = q.z;
    out.inside = p.w > 0.0 && all(abs(q.xy) < vec2(1.0)) && q.z < 1.0;
    return out;
}

fn texel(k: u32, at: vec3<f32>) -> f32 {
    let y = g.layers[k];
    return y.info.x * select(1.0, distance(at, y.eye.xyz), y.info.y > 0.5);
}

// How much of a light gets to a place on a surface with the normal `n`, by one of its maps. Several looks
// from other points of the light make the edges soft, so each needs to be blurred only a little; those of
// the surroundings more, which shine from everywhere.
fn visible(k: u32, at: vec3<f32>, n: vec3<f32>) -> f32 {
    let far = k >= u32(g.sky.x);
    // Along the normal by a few texels, against the surface shading itself.
    let p = in_map(k, at + n * texel(k, at) * select(2.0, 3.0, far));
    if (!p.inside) { return 1.0; }
    let by = (vec2(f32(k & 1u), f32((k >> 1u) & 1u)) - 0.5) * select(1.0, 4.0, far);
    let uv = p.uv + by / f32(textureDimensions(shadow_maps).x);
    return textureSampleCompareLevel(shadow_maps, shadow_sampler, uv, k, p.depth);
}

// How far behind the first thing the light meets a place is.
fn behind(k: u32, at: vec3<f32>) -> f32 {
    let p = in_map(k, at);
    if (!p.inside) { return 0.0; }
    let size = vec2<f32>(textureDimensions(shadow_maps));
    let i = vec2<i32>(p.uv * size);
    let info = g.layers[k].info;
    let near = info.z;
    let far = info.w;
    let z = textureLoad(shadow_maps, clamp(i, vec2(0), vec2<i32>(size) - 1), k, 0);
    if (info.y > 0.5) {
        return near * far / (far - p.depth * (far - near)) - near * far / (far - min(z, 0.99999) * (far - near));
    }
    return (p.depth - z) * (far - near);
}

// The map of a look from a lamp in which a place is.
fn map_of(i: u32, look: u32, at: vec3<f32>) -> u32 {
    let s = lights[i].shadow;
    let first = s.x + look * s.y;
    if (s.y < 2u) { return first; }
    let to = at - g.layers[first].eye.xyz;
    let a = abs(to);
    if (a.x >= a.y && a.x >= a.z) { return first + select(1u, 0u, to.x > 0.0); }
    if (a.y >= a.z) { return first + select(3u, 2u, to.y > 0.0); }
    return first + select(5u, 4u, to.z > 0.0);
}

struct Beam { l: vec3<f32>, power: vec3<f32>, wide: f32 }

// Where the light of a lamp comes from at a place, how strong it is there, and how wide the lamp looks. `from`
// is the point of the lamp, or the direction towards it.
fn beam(i: u32, from_there: vec3<f32>, at: vec3<f32>) -> Beam {
    let a = lights[i];
    if (a.place.w == 1.0) { return Beam(from_there, a.color.rgb, a.aim.w); }
    let to = from_there - at;
    let d2 = max(dot(to, to), 1e-4);
    let l = to / sqrt(d2);
    var power = a.color.rgb / d2;
    if (a.place.w == 2.0) { power *= max(dot(l, -a.aim.xyz), 0.0); }
    if (a.place.w == 3.0) {
        let cos_a = dot(-l, a.aim.xyz);
        let cone = smoothstep(a.spot.x, max(a.spot.y, a.spot.x + 1e-4), cos_a);
        power *= cone;
    }
    return Beam(l, power, a.aim.w / sqrt(d2));
}

// The same for one of the looks from it.
fn beam_of(i: u32, look: u32, at: vec3<f32>) -> Beam {
    let s = lights[i].shadow;
    if (s.y == 0u) { return beam(i, lights[i].place.xyz, at); }
    return beam(i, g.layers[s.x + look * s.y].eye.xyz, at);
}

fn fresnel(f0: vec3<f32>, x: f32) -> vec3<f32> {
    return f0 + (1.0 - f0) * pow(clamp(1.0 - x, 0.0, 1.0), 5.0);
}

// What a surface mirrors of a light (GGX, Smith, Schlick), its slant included. `a` is the roughness squared.
fn gloss(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, f0: vec3<f32>, a: f32) -> vec3<f32> {
    let nl = dot(n, l);
    if (nl <= 0.0) { return vec3(0.0); }
    let h = normalize(l + v);
    let nv = max(dot(n, v), 1e-3);
    let nh = max(dot(n, h), 0.0);
    let a2 = a * a;
    let d = nh * nh * (a2 - 1.0) + 1.0;
    let vis = 0.5 / (nl * sqrt(nv * nv * (1.0 - a2) + a2) + nv * sqrt(nl * nl * (1.0 - a2) + a2));
    return a2 / (PI * d * d) * vis * nl * fresnel(f0, max(dot(v, h), 0.0));
}

// A place on a surface.
struct Spot {
    at: vec3<f32>,
    // Of the shape, and with the fine relief on it.
    n: vec3<f32>,
    fine: vec3<f32>,
    v: vec3<f32>,
    base: vec3<f32>,
    rough: f32,
    metal: f32,
    // How much of the light goes into it before it comes out, and how far.
    soft: f32,
    radius: f32,
    // Clearcoat layer, glass transmission, IOR, and combined texture+contact AO.
    coat: f32,
    coat_rough: f32,
    transmission: f32,
    ior: f32,
    ao: f32,
    // Two directions on the surface in which light spreads in this pass, and how the normal turns there.
    spread: mat2x3<f32>,
    turn: mat2x3<f32>,
}

// How far red, green and blue go in skin.
const REACH = vec3<f32>(1.0, 0.36, 0.16);
const SKY = 8;

struct Entry { at: vec3<f32>, n: vec3<f32> }

// Where light of the colour `c` goes into a soft surface that comes out of it at `s`; one of four places.
fn entry(s: Spot, radius: f32, c: i32, k: u32) -> Entry {
    let r = radius * REACH[c] * g.reach[k & 3u];
    let sign = select(1.0, -1.0, (k & 2u) != 0u);
    let spread = s.spread[k & 1u] * sign;
    let turn = s.turn[k & 1u] * sign;
    // The surface falls away as it turns; a little above it, so that it doesn't shade itself.
    let at = s.at + spread * r + s.n * r * (0.12 - 0.5 * r * dot(turn, spread));
    return Entry(at, normalize(s.n + turn * r));
}

fn light_surface(s: Spot) -> vec3<f32> {
    let rough = s.rough;
    let soft = s.soft;
    let radius = s.radius;
    let f0 = mix(vec3(mix(0.04, 0.028, soft)), s.base, s.metal);
    let body = s.base * (1.0 - s.metal);
    // While things move a mirrored lamp stands still and is blurred; in the sum it is as wide as it is.
    let summing = g.flow.w > 0.5;
    var shine = vec3(0.0);
    var c = vec3(0.0);
    for (var i = 0u; i < u32(g.mode.y); i++) {
        let shaded = lights[i].shadow.y > 0u;
        let looks = max(lights[i].shadow.z, 1u);
        // Light that spreads in a surface is looked for in four places, whatever the number of looks.
        let times = select(looks, max(looks, 4u), soft > 0.0);
        var into = vec3(0.0);
        var open = 0.0;
        for (var j = 0u; j < times; j++) {
            let look = j % looks;
            let b = beam_of(i, look, s.at);
            let nl = dot(s.n, b.l);
            var seen = f32(nl > 0.0);
            if (shaded && nl > 0.0) { seen = visible(map_of(i, look, s.at), s.at, s.n); }
            open += seen;
            if (summing && seen > 0.0 && j < looks) {
                let a = clamp(rough * rough + b.wide * 0.12, 0.0015, 1.0);
                var one = gloss(s.fine, s.v, b.l, f0, a);
                // Oil on the skin is smoother than the skin.
                if (soft > 0.0) { one = mix(one, gloss(s.fine, s.v, b.l, f0, clamp(a - rough * rough * 0.68, 0.0015, 1.0)), 0.18); }
                if (s.coat > 0.0) {
                    let ac = clamp(s.coat_rough * s.coat_rough + b.wide * 0.08, 0.001, 1.0);
                    one += gloss(s.n, s.v, b.l, vec3(0.04), ac) * s.coat;
                }
                shine += one * b.power * seen / f32(looks);
            }
            var here = b.power * max(dot(s.fine, b.l), 0.0) * seen;
            if (soft > 0.0) {
                var soaked = vec3(0.0);
                for (var k = 0; k < 3; k++) {
                    let e = entry(s, radius, k, j);
                    let t = beam_of(i, look, e.at);
                    var x = max(dot(e.n, t.l), 0.0);
                    if (x > 0.0 && shaded) { x *= visible(map_of(i, look, e.at), e.at, e.n); }
                    soaked[k] = x * t.power[k];
                }
                here = mix(here, soaked, soft);
                // Thin parts let light through from behind: ears, nostrils.
                if (shaded && nl < 0.3) {
                    let deep = max(behind(map_of(i, look, s.at), s.at - s.n * radius * 0.2), 0.0) / (REACH * radius * 2.2);
                    here += b.power * exp(-deep * deep) * vec3(1.0, 0.42, 0.26) * clamp(0.3 - nl, 0.0, 1.0) * 0.35 * soft;
                }
            }
            into += here;
        }
        if (!summing && open > 0.0) {
            let b = beam(i, lights[i].place.xyz, s.at);
            let a = clamp(rough * rough + b.wide * 0.35, 0.0015, 1.0);
            var one = gloss(s.fine, s.v, b.l, f0, a);
            if (soft > 0.0) { one = mix(one, gloss(s.fine, s.v, b.l, f0, clamp(a - rough * rough * 0.68, 0.0015, 1.0)), 0.18); }
            if (s.coat > 0.0) {
                let ac = clamp(s.coat_rough * s.coat_rough + b.wide * 0.25, 0.001, 1.0);
                one += gloss(s.n, s.v, b.l, vec3(0.04), ac) * s.coat;
            }
            shine += one * b.power * open / f32(times);
        }
        c += body / PI * (1.0 - f0) * into / f32(times);
    }

    // Light from all around: diffuse from the normal's side, mirror-like from the reflection's.
    let nv = max(dot(s.fine, s.v), 0.0);
    let f = f0 + (max(vec3(1.0 - rough), f0) - f0) * pow(1.0 - nv, 5.0);
    let r = reflect(-s.v, s.fine);
    // Whether the light of each look gets there, and how much it is: at the place itself, and where red, green
    // and blue go in.
    var seen: array<vec4<f32>, SKY>;
    var much: array<vec4<f32>, SKY>;
    var all = vec4(0.0);
    var gets = vec4(0.0);
    var mirror = 0.0;
    var clear = 0.0;
    var open_soft = vec3(0.0);
    let looks = min(i32(g.sky.y), SKY);
    for (var j = 0; j < looks; j++) {
        let map = u32(g.sky.x) + u32(j);
        let d = g.layers[map].eye.xyz;
        let light = g.layers[map].light.rgb / PI;
        let b = brightness(light);
        var v = vec4(1.0);
        var w = vec4(0.0);
        if (dot(s.n, d) > 0.0) {
            v.x = visible(map, s.at, s.n);
            w.x = b * max(dot(s.fine, d), 0.0);
            let x = b * max(dot(r, d), 0.0);
            mirror += x;
            clear += x * v.x;
        }
        if (soft > 0.0) {
            for (var k = 0; k < 3; k++) {
                let e = entry(s, radius, k, u32(j));
                open_soft[k] += ambient(e.n)[k];
                let x = dot(e.n, d);
                if (x > 0.0) {
                    w[k + 1] = light[k] * x;
                    v[k + 1] = visible(map, e.at, e.n);
                }
            }
        }
        seen[j] = v;
        much[j] = w;
        all += w;
        gets += w * v;
    }
    // Without any shadow it is known exactly. What part of it gets there the looks tell, each by how much it
    // differs from what the others say; so the mean is right, and in the open and in the dark there is no
    // noise at all.
    let whole = ambient(s.fine);
    open_soft /= f32(max(looks, 1));
    let known = vec4(brightness(whole), open_soft);
    let doubt = known * 0.3 + 1e-6;
    var rest = vec4(0.0);
    var by_look = vec3(0.0);
    var part = vec4(select(1.0, 0.0, looks > 0));
    for (var j = 0; j < looks; j++) {
        let others = (gets - much[j] * seen[j] + doubt) / (all - much[j] + doubt);
        let off = (seen[j] - others) / f32(looks);
        part += others / f32(looks);
        rest += off * much[j];
        let d = g.layers[u32(g.sky.x) + u32(j)].eye.xyz;
        by_look += off.x * g.layers[u32(g.sky.x) + u32(j)].light.rgb / PI * max(dot(s.fine, d), 0.0) * f32(dot(s.n, d) > 0.0);
    }
    var into = whole * part.x + by_look;
    if (soft > 0.0) { into = mix(into, open_soft * part.yzw + rest.yzw, soft); }
    let doubted = brightness(ambient(r)) * 0.3 * f32(max(looks, 1)) / f32(SKY) + 1e-6;
    let env_vis = (clear + doubted) / (mirror + doubted);
    let ao_spec = mix(1.0, s.ao, 0.65);
    shine += mirrored(r, rough) * f * mix(1.0, 0.75, rough) * env_vis * ao_spec * g.mode.z;
    if (s.coat > 0.0) {
        let rc = reflect(-s.v, s.n);
        let nvc = max(dot(s.n, s.v), 0.0);
        let fc = 0.04 + (max(1.0 - s.coat_rough, 0.04) - 0.04) * pow(1.0 - nvc, 5.0);
        shine += mirrored(rc, s.coat_rough) * fc * s.coat * env_vis * ao_spec * g.mode.z;
    }
    var diffuse = c + into * body * (1.0 - f) * s.ao * g.mode.z;
    if (s.transmission > 0.01) {
        let refr_d = refract(-s.v, s.fine, 1.0 / s.ior);
        let d_use = select(refr_d, -s.v, dot(refr_d, refr_d) < 1e-4);
        let refr_env = mirrored(d_use, rough * 0.5) * s.base * g.mode.z;
        diffuse = mix(diffuse, refr_env * (1.0 - f), s.transmission);
    }
    return diffuse + shine;
}

fn bell(width: f32, x: f32) -> f32 {
    return exp(-0.5 * x * x / (width * width)) / (2.5066 * width);
}

// Light on a hair: mirrored by its outside, let through it, and mirrored by its far side, which gives it
// colour (after Marschner, in the short form of Karis). `open` is how much of the light gets there.
fn hair(l: vec3<f32>, v: vec3<f32>, t: vec3<f32>, color: vec3<f32>, rough: f32, open: f32) -> vec3<f32> {
    let sl = clamp(dot(t, l), -1.0, 1.0);
    let sv = clamp(dot(t, v), -1.0, 1.0);
    let cd = max(cos(0.5 * abs(asin(sv) - asin(sl))), 0.1);
    let lp = l - sl * t;
    let vp = v - sv * t;
    let cp = dot(lp, vp) * inverseSqrt(dot(lp, lp) * dot(vp, vp) + 1e-4);
    let half_p = sqrt(clamp(0.5 + 0.5 * cp, 0.0, 1.0));
    let shift = 0.035;
    let b = max(rough * rough, 0.03);
    let x = sl + sv;
    let f0 = vec3(0.0465);
    var s = vec3(bell(b, x + shift * 2.0) * 0.25 * half_p) * fresnel(f0, sqrt(clamp(0.5 + 0.5 * dot(v, l), 0.0, 1.0)));
    let a = 1.0 / (1.19 / cd + 0.36 * cd);
    let h = clamp(half_p * (1.0 + a * (0.6 - 0.8 * cp)), 0.0, 1.0);
    let f2 = 1.0 - fresnel(f0, cd * sqrt(1.0 - h * h));
    let through = pow(color, vec3(0.5 * sqrt(max(1.0 - h * h * a * a, 0.0)) / cd));
    s += bell(b * 0.5, x - shift) * exp(-3.65 * cp - 3.98) * f2 * f2 * through;
    let f3 = fresnel(f0, cd * 0.5);
    s += bell(b * 2.0, x - shift * 4.0) * exp(17.0 * cp - 16.78) * (1.0 - f3) * (1.0 - f3) * f3 * pow(color, vec3(0.8 / cd));
    // What goes from hair to hair many times.
    let n = normalize(v - t * sv);
    let grey = max(brightness(color), 1e-4);
    let tint = pow(color / grey, vec3(1.0 - open));
    return (s + sqrt(color) * tint * (dot(n, l) + 1.0) / (4.0 * PI)) * open;
}

// How much of a light gets to a hair through those before it.
fn through_hair(k: u32, at: vec3<f32>, thick: f32) -> f32 {
    return exp(-max(behind(k, at) - thick * 3.0, 0.0) / (thick * 28.0));
}

fn light_hair(at: vec3<f32>, t: vec3<f32>, v: vec3<f32>, color: vec3<f32>, rough: f32, thick: f32) -> vec3<f32> {
    var c = vec3(0.0);
    let col = clamp(color, vec3(0.002), vec3(0.98));
    for (var i = 0u; i < u32(g.mode.y); i++) {
        let b = beam(i, lights[i].place.xyz, at);
        var open = 1.0;
        if (lights[i].shadow.y > 0u) {
            let looks = max(lights[i].shadow.z, 1u);
            open = 0.0;
            for (var j = 0u; j < looks; j++) { open += through_hair(map_of(i, j, at), at, thick); }
            open /= f32(looks);
        }
        c += hair(b.l, v, t, col, clamp(rough + b.wide * 0.3, 0.05, 1.0), open) * b.power;
    }
    // Of the surroundings only some looks in each pass.
    let looks = u32(g.sky.y);
    let some = min(looks, 3u);
    for (var j = 0u; j < some; j++) {
        let map = u32(g.sky.x) + (u32(g.sky.w) + j) % looks;
        let y = g.layers[map];
        c += hair(y.eye.xyz, v, t, col, max(rough, 0.4), through_hair(map, at, thick)) * y.light.rgb * g.mode.z / f32(some);
    }
    return c;
}

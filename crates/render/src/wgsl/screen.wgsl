// The whole screen: what is behind everything, the grid, outlines, and how passes become a picture.

fn behind_all(in: Screen) -> vec3<f32> {
    let t = in.at.y * 0.5 + 0.5;
    if (g.mode.x != 1.0 && g.mode.x != 3.0) { return mix(vec3(0.196, 0.200, 0.212), vec3(0.262, 0.270, 0.290), t); }
    return mix(g.low.rgb, g.high.rgb, t);
}

@fragment
fn background_fs(in: Screen) -> @location(0) vec4<f32> {
    return vec4(behind_all(in), 1.0);
}

// ---- From passes to a picture

@group(1) @binding(0) var<storage, read> sums: array<vec4<f32>>;
@group(1) @binding(1) var seen_image: texture_2d<f32>;
@group(1) @binding(2) var depth_image: texture_depth_2d;
@group(1) @binding(3) var sky_bg_image: texture_2d<f32>;
@group(1) @binding(4) var sky_bg_sampler: sampler;

fn average(at: vec2<i32>) -> vec4<f32> {
    return sums[u32(at.y) * u32(g.size.x) + u32(at.x)] / g.high.w;
}

// Blender 4.x AgX filmic tone mapping: preserves vivid colour saturation cleanly without harsh neon clipping.
fn agx_curve(v: vec3<f32>) -> vec3<f32> {
    let v2 = v * v;
    let v4 = v2 * v2;
    return 15.5 * v4 * v2 - 40.14 * v4 * v + 31.96 * v4 - 6.868 * v2 * v + 0.4298 * v2 + 0.1191 * v - 0.00232;
}

fn tone(c: vec3<f32>) -> vec3<f32> {
    let exposed = max(c * max(g.tone.x, 0.05), vec3(0.0));
    let agx_in = mat3x3<f32>(
        vec3(0.84247906, 0.04232824, 0.04237565),
        vec3(0.07843360, 0.87846864, 0.07843360),
        vec3(0.07922375, 0.07916613, 0.87914297),
    );
    let agx_out = mat3x3<f32>(
        vec3( 1.19687900, -0.05289685, -0.05297163),
        vec3(-0.09802088,  1.15190313, -0.09804345),
        vec3(-0.09902975, -0.09896118,  1.15107367),
    );
    var v = agx_in * exposed;
    v = clamp((log2(max(v, vec3(1e-6))) + 12.47393) / 16.5, vec3(0.0), vec3(1.0));
    v = agx_curve(v);
    v = agx_out * v;
    // Slight punchy look while staying strictly in [0, 1].
    v = clamp(v, vec3(0.0), vec3(1.0));
    return pow(v, vec3(2.2));
}

fn hdri_backdrop(in: Screen) -> vec3<f32> {
    let near4 = g.inverse * vec4(in.at, 1.0, 1.0);
    let far4 = g.inverse * vec4(in.at, 1e-4, 1.0);
    let dir = normalize(far4.xyz / far4.w - near4.xyz / near4.w);
    let uv = vec2(0.5 - atan2(dir.y, dir.x) / (2.0 * PI) + g.tone.z, acos(clamp(dir.z, -1.0, 1.0)) / PI);
    let hdr = textureSampleLevel(sky_bg_image, sky_bg_sampler, uv, 0.0).rgb * max(g.mode.z, 0.25);
    return encode(tone(hdr));
}

struct Finished {
    @location(0) color: vec4<f32>,
    // For what is drawn over it.
    @builtin(frag_depth) depth: f32,
}

// The light as colours of the screen. After a movement what was seen then goes over into the sum.
@fragment
fn finish_fs(in: Screen) -> Finished {
    let at = vec2<i32>(in.clip.xy);
    var s = vec4(0.0);
    if (g.flow.z < 1.0) { s = textureLoad(seen_image, at, 0); }
    if (g.flow.z > 0.0) { s = mix(s, average(at), g.flow.z); }
    var c = select(behind_all(in), hdri_backdrop(in), g.tone.y > 0.5);
    if (s.a > 0.001) { c = mix(c, encode(tone(max(s.rgb / s.a, vec3(0.0)))), min(s.a, 1.0)); }
    // Less than a step of brightness, against bands in smooth gradients.
    let grain = fract(52.9829189 * fract(dot(in.clip.xy, vec2(0.06711056, 0.00583715)))) - 0.5;
    return Finished(vec4(c + grain / 255.0, 1.0), textureLoad(depth_image, at, 0));
}

// ---- While things move: each picture takes over what was seen in the one before, at its new place

struct Seen {
    @location(0) light: vec4<f32>,
    // How deep it is, of how many passes the light is the average, and how much of it is that of strands.
    @location(1) known: vec4<f32>,
}

@group(1) @binding(0) var pass_image: texture_2d<f32>;
@group(1) @binding(1) var pass_moved: texture_2d<f32>;
@group(1) @binding(2) var pass_depth: texture_depth_2d;
@group(1) @binding(3) var old_image: texture_2d<f32>;
@group(1) @binding(4) var old_known: texture_2d<f32>;
@group(1) @binding(5) var old_sampler: sampler;
@group(1) @binding(6) var near_image: texture_2d<f32>;

const TILE = 8;

// The movement of the nearest thing in a square of pixels. Without a depth there is nothing in it.
@fragment
fn near_fs(in: Screen) -> @location(0) vec4<f32> {
    let first = vec2<i32>(in.clip.xy) * TILE;
    let top = vec2<i32>(textureDimensions(pass_depth)) - 1;
    var z = 0.0;
    var by = vec2(0);
    for (var i = 0; i < TILE * TILE; i++) {
        let c = min(first + vec2(i % TILE, i / TILE), top);
        let d = textureLoad(pass_depth, c, 0);
        if (d > z) {
            z = d;
            by = c;
        }
    }
    return select(vec4(0.0), textureLoad(pass_moved, by, 0), z > 0.0);
}

// How the thing closest to a place where nothing is moves. What is behind everything has no movement of its
// own, so it goes along; then the thin ends of hair, which are not there in every pass, keep their place.
fn beside(at: vec2<i32>) -> vec4<f32> {
    let edge = vec2<i32>(textureDimensions(near_image)) - 1;
    let own = at / TILE;
    var any_near = vec4(0.0);
    for (var i = 0; i < 9 && any_near.z <= 0.0; i++) {
        any_near = textureLoad(near_image, clamp(own + vec2(i % 3, i / 3) - 1, vec2(0), edge), 0);
    }
    if (any_near.z <= 0.0) { return any_near; }
    let top = vec2<i32>(textureDimensions(pass_depth)) - 1;
    for (var k = 0; k < 7; k++) {
        let r = f32(2 + k + k * k / 4);
        for (var i = 0; i < 8; i++) {
            let a = (f32(i) + f32(k & 1) * 0.5) * 0.785398;
            let c = clamp(at + vec2<i32>(round(r * vec2(cos(a), sin(a)))), vec2(0), top);
            if (textureLoad(pass_depth, c, 0) > 0.0) { return textureLoad(pass_moved, c, 0); }
        }
    }
    return any_near;
}

fn depth_of(z: f32) -> f32 {
    if (z <= 0.0) { return 0.0; }
    return max(select(z * g.to_depth.x + g.to_depth.y, g.to_depth.x / (z + g.to_depth.y), g.to_depth.z > 0.5), 1e-3);
}

// Sharper than the mean of the four around a place, so that a picture that moves on and on stays clear.
fn sharp(uv: vec2<f32>, size: vec2<f32>) -> vec4<f32> {
    let p = uv * size;
    let i = floor(p - 0.5) + 0.5;
    let f = p - i;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let a = (i - 1.0) / size;
    let b = (i + w2 / w12) / size;
    let c = (i + 2.0) / size;
    var sum = textureSampleLevel(old_image, old_sampler, vec2(b.x, b.y), 0.0) * w12.x * w12.y;
    sum += textureSampleLevel(old_image, old_sampler, vec2(b.x, a.y), 0.0) * w12.x * w0.y;
    sum += textureSampleLevel(old_image, old_sampler, vec2(a.x, b.y), 0.0) * w0.x * w12.y;
    sum += textureSampleLevel(old_image, old_sampler, vec2(c.x, b.y), 0.0) * w3.x * w12.y;
    sum += textureSampleLevel(old_image, old_sampler, vec2(b.x, c.y), 0.0) * w12.x * w3.y;
    return sum / (w12.x * w12.y + w12.x * w0.y + w0.x * w12.y + w3.x * w12.y + w12.x * w3.y);
}

// Whether there are strands somewhere around a pixel, and how much they go along with something that moves
// by so much. What was seen through lashes is of no use for the eye when they sweep over it.
fn strands_near(at: vec2<i32>, by: vec2<f32>) -> vec2<f32> {
    let edge = vec2<i32>(textureDimensions(near_image)) - 1;
    var there = 0.0;
    var furthest = 0.0;
    for (var i = 0; i < 9; i++) {
        let c = clamp(at / TILE + vec2(i % 3, i / 3) - 1, vec2(0), edge);
        let s = textureLoad(near_image, c, 0);
        if (s.w > 1.5) {
            there = 1.0;
            furthest = max(furthest, length((s.xy - by) * g.size.xy));
        }
    }
    return vec2(there, 1.0 - smoothstep(1.5, 5.0, furthest));
}

@fragment
fn follow_fs(in: Screen) -> Seen {
    let at = vec2<i32>(in.clip.xy);
    let top = vec2<i32>(textureDimensions(pass_image)) - 1;
    let now = textureLoad(pass_image, at, 0);
    let here = textureLoad(pass_depth, at, 0);
    // The nearest thing around says where a pixel was: an edge belongs to what is before.
    // But each strand goes its own way.
    let own = f32(textureLoad(pass_moved, at, 0).w > 1.5);
    var z = here;
    var last = here;
    var nearest = at;
    for (var i = 0; i < 9 && own < 0.5; i++) {
        let by = clamp(at + vec2(i % 3, i / 3) - 1, vec2(0), top);
        let d = textureLoad(pass_depth, by, 0);
        last = min(last, d);
        if (d > z) {
            z = d;
            nearest = by;
        }
    }
    var m = textureLoad(pass_moved, nearest, 0);
    let empty = z <= 0.0;
    if (empty) { m = beside(at); }
    if (m.z <= 0.0) { return Seen(now, vec4(0.0, 1.0, 0.0, 1.0)); }
    let depth = depth_of(z);
    let strand = m.w > 1.5;
    let size = vec2<f32>(textureDimensions(old_image));
    let uv = in.clip.xy / g.size.xy + m.xy;

    let p = uv * size - 0.5;
    let corner = floor(p);
    let f = p - corner;
    var sum = vec4(0.0);
    var known = vec4(0.0);
    var weight = 0.0;
    var strands = vec2(-1.0);
    var least = vec4(1e9);
    var highest = vec4(-1e9);
    for (var i = 0; i < 4; i++) {
        let by = vec2(f32(i & 1), f32(i >> 1u));
        let c = corner + by;
        if (any(c < vec2(0.0)) || any(c >= size)) { continue; }
        var k = textureLoad(old_known, vec2<i32>(c), 0);
        // Of several passes some meet a strand and some what is behind it. So the past counts as much as it
        // is likely that this pass finds what it does. But a few passes are always kept, against dots.
        if (k.b > 0.02) {
            var trust = 0.0;
            var few = 4.0;
            if (strand) {
                let before = max(m.z - k.r, 0.0) / (m.z * 0.01);
                trust = min(k.b * 4.0, 1.0) / (1.0 + before * before);
            } else {
                if (strands.x < 0.0) { strands = strands_near(at, m.xy); }
                if (!empty && k.r < m.z && strands.x == 0.0) { continue; }
                trust = min((1.0 - k.b) * 4.0, 1.0);
                if (strands.x > 0.0) { few *= strands.y; }
            }
            k.g = max(k.g * trust * few * 0.25, min(k.g, few));
        } else if (!empty && k.r > 0.0 && k.r < m.z) {
            // Something had covered it.
            continue;
        }
        let w = mix(1.0 - f.x, f.x, by.x) * mix(1.0 - f.y, f.y, by.y);
        let v = textureLoad(old_image, vec2<i32>(c), 0);
        sum += v * w;
        known += k * w;
        least = min(least, v);
        highest = max(highest, v);
        weight += w;
    }
    if (weight < 0.02) { return Seen(now, vec4(depth, 1.0, own, 1.0)); }
    known /= weight;
    var old = sum / weight;
    if (weight > 0.999) { old = clamp(sharp(uv, size), least, highest); }
    var most = g.flow.x;
    if (!strand && !empty) {
        // What is mirrored changes with the view, so there the past counts less.
        most = mix(most, min(most, 5.0), m.w);
        // The edge of something round is made of other parts of it in each picture, and would grow.
        if (known.b < 0.02 && (last <= 0.0 || depth_of(last) > depth * 1.02)) { most = min(most, 6.0); }
    }
    let n = min(known.g + 1.0, most);
    let hairy = mix(known.b, own, 1.0 / n);
    return Seen(mix(old, now, 1.0 / n), vec4(select(depth, mix(known.r, depth, 1.0 / n), hairy > 0.02), n, hairy, 1.0));
}

@group(1) @binding(0) var<storage, read> done_sums: array<vec4<f32>>;

// Before things move again: what is seen, which may come from the sum, is what the next picture goes on from.
@fragment
fn settle_fs(in: Screen) -> Seen {
    let at = vec2<i32>(in.clip.xy);
    let known = textureLoad(old_known, at, 0);
    let sum = done_sums[u32(at.y) * u32(g.size.x) + u32(at.x)] / g.high.w;
    let n = min(max(known.g, g.high.w * g.flow.z), g.flow.x);
    return Seen(mix(textureLoad(old_image, at, 0), sum, g.flow.z), vec4(known.r, n, known.b, 1.0));
}

struct GridOut {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
}

fn grid_line(p: vec2<f32>, step: f32) -> f32 {
    let q = p / step;
    let w = fwidth(q);
    let d = abs(fract(q - 0.5) - 0.5) / max(w, vec2(1e-6));
    let line = 1.0 - min(min(d.x, d.y), 1.0);
    // Lines closer than a few pixels fade out instead of shimmering.
    return line * clamp(1.4 - max(w.x, w.y) * 4.0, 0.0, 1.0);
}

@fragment
fn grid_fs(in: Screen) -> GridOut {
    let near4 = g.inverse * vec4(in.at, 1.0, 1.0);
    let far4 = g.inverse * vec4(in.at, 1e-4, 1.0);
    let a = near4.xyz / near4.w;
    let dir = far4.xyz / far4.w - a;
    let axis = u32(g.overlay.w);
    let t = -a[axis] / dir[axis];
    let p = a + dir * t;
    let u = (axis + 1u) % 3u;
    let v = (axis + 2u) % 3u;
    let at = vec2(p[u], p[v]);
    let step = g.overlay.z;
    let fine = grid_line(at, step) * 0.22;
    let coarse = grid_line(at, step * 10.0) * 0.42;
    var color = vec4(0.62, 0.64, 0.68, max(fine, coarse));
    // The two axes in the plane, in their colours.
    let w = fwidth(at);
    let ends = array<vec3<f32>, 3>(vec3(0.93, 0.27, 0.32), vec3(0.48, 0.78, 0.18), vec3(0.25, 0.55, 0.96));
    let on_u = 1.0 - min(abs(at.y) / max(w.y, 1e-6) / 1.3, 1.0);
    let on_v = 1.0 - min(abs(at.x) / max(w.x, 1e-6) / 1.3, 1.0);
    if (on_u > 0.0) { color = vec4(ends[u], max(on_u * 0.85, color.a)); }
    if (on_v > 0.0) { color = vec4(ends[v], max(on_v * 0.85, color.a)); }
    let fade = 1.0 - smoothstep(0.25, 1.0, length(p - g.eye.xyz) / g.mode.w);
    var out: GridOut;
    let clip = g.matrix * vec4(p, 1.0);
    // A little behind, so that a floor at zero covers it.
    out.depth = clamp(clip.z / clip.w * 0.9998 - g.overlay.y, 0.0, 1.0);
    // Outside the sight: behind the eye, or too far along.
    let seen = f32(t > 0.0 || g.size.w > 0.5);
    let steep = clamp(abs(normalize(dir)[axis]) * 12.0, 0.0, 1.0);
    out.color = vec4(color.rgb, color.a * fade * seen * steep);
    return out;
}

@group(1) @binding(0) var mask: texture_2d<f32>;

@fragment
fn outline_fs(in: Screen) -> @location(0) vec4<f32> {
    let at = vec2<i32>(in.clip.xy);
    let here = textureLoad(mask, at, 0).r;
    let top = vec2<i32>(textureDimensions(mask)) - 1;
    let r = max(i32(round(g.size.z * 1.6)), 1);
    var most = 0.0;
    var hits = 0.0;
    for (var x = -r; x <= r; x++) {
        for (var y = -r; y <= r; y++) {
            if (x * x + y * y > r * r + 1) { continue; }
            let m = textureLoad(mask, clamp(at + vec2(x, y), vec2(0), top), 0).r;
            if (abs(m - here) > 0.1) {
                hits += 1.0;
                most = max(most, max(m, here));
            }
        }
    }
    if (hits == 0.0) { discard; }
    let color = select(vec3(0.93, 0.36, 0.08), vec3(1.0, 0.66, 0.22), most > 0.75);
    return vec4(color, clamp(hits / 3.0, 0.0, 1.0) * select(1.0, 0.35, here > 0.1));
}

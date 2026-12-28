// Strands: ribbons that face the eye. Two corners stand for each point of them.

struct StrandPoint { x: f32, y: f32, z: f32, radius: f32, along: u32, paint: u32 }
@group(3) @binding(0) var<storage, read> points: array<StrandPoint>;
// Where they were in the picture before.
@group(3) @binding(1) var<storage, read> points_before: array<StrandPoint>;

struct Ribbon {
    at: vec3<f32>,
    along: vec3<f32>,
    side: vec3<f32>,
    // -1 to 1 from one side to the other; the half thickness; how much of its pixels it covers.
    across: vec3<f32>,
    // From 0 to 1, the same all along a strand.
    chance: f32,
}

// Corner `k`, turned to face `eye` (a direction when w is 1). `pixel` is the size of one at a distance of 1.
fn ribbon(k: u32, world: mat4x4<f32>, eye: vec4<f32>, pixel: f32, thicker: f32) -> Ribbon {
    let p = points[k >> 1u];
    let at = (world * vec4(p.x, p.y, p.z, 1.0)).xyz;
    let along = unpack4x8snorm(p.along);
    var out: Ribbon;
    out.along = normalize((world * vec4(along.xyz, 0.0)).xyz + vec3(0.0, 0.0, 1e-9));
    out.chance = f32(p.along >> 24u) / 256.0;
    let to = select(eye.xyz - at, eye.xyz, eye.w > 0.5);
    let side = cross(out.along, normalize(to));
    let l = length(side);
    out.side = select(vec3(1.0, 0.0, 0.0), side / max(l, 1e-6), l > 1e-5);
    let half_width = p.radius * length(world[0].xyz);
    // Thinner than a pixel it would come and go; so it is drawn wider and covers less.
    let least = pixel * select(length(to), 1.0, eye.w > 0.5) * 0.5;
    let drawn = max(half_width * thicker, least);
    let x = select(-1.0, 1.0, (k & 1u) != 0u);
    out.across = vec3(x, half_width, half_width * thicker / max(drawn, 1e-9));
    out.at = at + out.side * x * drawn;
    return out;
}

fn viewer() -> vec4<f32> {
    let flat = g.size.w > 0.5;
    return vec4(select(g.eye.xyz, g.back.xyz, flat), f32(flat));
}

struct Strand {
    @builtin(position) clip: vec4<f32>,
    @location(0) at: vec3<f32>,
    @location(1) along: vec3<f32>,
    @location(2) side: vec3<f32>,
    @location(3) across: vec3<f32>,
    @location(4) paint: vec4<f32>,
    @location(5) was: vec4<f32>,
    @location(6) @interpolate(flat) what: vec3<u32>,
}

fn paint_of(k: u32) -> vec4<f32> {
    let c = unpack4x8unorm(points[k >> 1u].paint);
    return vec4(decode(c.rgb), c.a);
}

fn strand_was(k: u32, i: u32, r: Ribbon) -> vec4<f32> {
    if (g.flow.y <= 0.5) { return was_at(r.at); }
    let p = points[k >> 1u];
    let q = points_before[k >> 1u];
    let o = objects[i];
    let by = (o.before * vec4(q.x, q.y, q.z, 1.0)).xyz - (o.world * vec4(p.x, p.y, p.z, 1.0)).xyz;
    return was_at(r.at + by);
}

@vertex
fn strand_vs(@builtin(vertex_index) k: u32, @builtin(instance_index) i: u32) -> Strand {
    let o = objects[i];
    let r = ribbon(k, o.world, viewer(), g.low.w, 1.0);
    var out: Strand;
    out.clip = g.matrix * vec4(r.at, 1.0);
    out.at = r.at;
    out.along = r.along;
    out.side = r.side;
    out.across = r.across;
    out.paint = paint_of(k);
    out.was = strand_was(k, i, r);
    out.what = vec3(slots[o.info.x], o.info.z << 1u, u32(r.chance * 256.0));
    return out;
}

@vertex
fn strand_shadow_vs(@builtin(vertex_index) k: u32, @builtin(instance_index) i: u32) -> @builtin(position) vec4<f32> {
    let y = g.layers[i >> 24u];
    let r = ribbon(k, objects[i & 0xffffffu].world, y.eye, 0.0, g.chance.w);
    return y.matrix * vec4(r.at, 1.0);
}

@vertex
fn strand_mask_vs(@builtin(vertex_index) k: u32, @builtin(instance_index) i: u32) -> Mask {
    let o = objects[i];
    let r = ribbon(k, o.world, viewer(), g.low.w, 1.0);
    var out: Mask;
    out.clip = g.matrix * vec4(r.at, 1.0);
    out.value = select(0.5, 1.0, (o.info.z & 4u) != 0u);
    return out;
}

fn rounded(in: Strand) -> vec3<f32> {
    let x = clamp(in.across.x, -1.0, 1.0);
    return normalize(in.side * x + normalize(cross(in.side, in.along)) * sqrt(max(1.0 - x * x, 0.0)));
}

// Which of the four samples of a pixel a strand fills that is thinner than the pixel.
fn part(in: Strand) -> u32 {
    let want = in.across.z * 4.0 + f32(in.what.z) / 256.0;
    let first = in.what.z & 3u;
    var mask = 0u;
    for (var i = 0u; i < 4u; i++) {
        if (f32(i) + 1.0 <= want) { mask |= 1u << ((first + i) & 3u); }
    }
    return mask;
}

struct Partly {
    @location(0) color: vec4<f32>,
    @builtin(sample_mask) mask: u32,
}

@fragment
fn solid_strand_fs(in: Strand) -> Partly {
    let m = materials[in.what.x];
    let c = encode(solid(rounded(in), mix(m.color.rgb, in.paint.rgb, in.paint.a)) + m.emission.rgb * 0.25);
    return Partly(vec4(c, 1.0), part(in));
}

// Whether a strand that is thinner than a pixel is left out of this pass. It is there in as many of them
// as it covers of the pixel.
fn left_out(cover: f32, chance: f32) -> bool {
    return fract(chance + g.chance.z) >= cover;
}

// The same while things move, but for each pixel by itself: then there is some of each strand in every pass,
// and one can see where it went.
fn left_out_here(cover: f32, chance: f32, clip: vec4<f32>) -> bool {
    let here = fract(52.9829189 * fract(dot(floor(clip.xy), vec2(0.06711056, 0.00583715))));
    return left_out(cover, chance + select(here, 0.0, g.flow.w > 0.5));
}

@fragment
fn found_strand_fs(in: Strand) -> Found {
    if (left_out_here(in.across.z, f32(in.what.z) / 256.0, in.clip)) { discard; }
    let m = materials[in.what.x];
    let n = rounded(in);
    let color = mix(m.color.rgb, in.paint.rgb, in.paint.a);
    return Found(vec4(m.emission.rgb, 1.0), moved_by(in.clip, in.was, 2.0), to_light(n, n, color, m.emission.a, m.color.a, in.what.x, in.clip));
}

// Hair is lit at its points: light changes little from one to the next, and there are fewer than pixels.
struct Hair {
    @builtin(position) clip: vec4<f32>,
    @location(0) light: vec3<f32>,
    @location(1) was: vec4<f32>,
    // How much of its pixels it covers, and its chance.
    @location(2) cover: vec2<f32>,
}

@vertex
fn hair_vs(@builtin(vertex_index) k: u32, @builtin(instance_index) i: u32) -> Hair {
    let o = objects[i];
    var r = ribbon(k, o.world, viewer(), g.low.w, 1.0);
    let middle = r.at - r.side * r.across.x * r.across.y / max(r.across.z, 1e-6);
    var out: Hair;
    let summing = g.flow.w > 0.5;
    if (summing && left_out(r.across.z, r.chance)) { r.at = middle; }
    out.cover = vec2(r.across.z, r.chance);
    out.clip = g.matrix * vec4(r.at, 1.0);
    out.was = strand_was(k, i, r);
    // Light is the most work, so it is not done for what isn't there; but beyond the end of what is there.
    if (summing && left_out(r.across.z + 0.1, r.chance)) { return out; }
    let m = materials[slots[o.info.x]];
    let paint = paint_of(k);
    let base = mix(m.color.rgb, paint.rgb, paint.a);
    out.light = light_hair(middle, r.along, to_eye(middle), base, m.emission.a, r.across.y) + m.emission.rgb;
    return out;
}

@fragment
fn hair_fs(in: Hair) -> Found {
    if (left_out_here(in.cover.x, in.cover.y, in.clip) && g.flow.w < 0.5) { discard; }
    return Found(vec4(in.light, 1.0), moved_by(in.clip, in.was, 2.0), vec4(0u));
}

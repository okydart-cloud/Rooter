// What all shaders know: the view, the objects, their materials and the lamps.

// One look at the scene from a light.
struct Layer {
    // World to the shadow map.
    matrix: mat4x4<f32>,
    // Where the light is; with 1 the direction towards it.
    eye: vec4<f32>,
    // Size of a texel (at a distance of 1 when the rays spread), 1 when they spread, nearest and furthest distance.
    info: vec4<f32>,
    // Of the surroundings: their light from there, over how likely it was that this direction was chosen.
    light: vec4<f32>,
}

struct Globals {
    matrix: mat4x4<f32>,
    inverse: mat4x4<f32>,
    // The view of the picture before this one, without the shift of a pass, and how to get a depth from a place in it.
    before: mat4x4<f32>,
    depth_before: vec4<f32>,
    // Where the eye was then; with 0 the direction towards it.
    eye_before: vec4<f32>,
    eye: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    // Towards the viewer.
    back: vec4<f32>,
    // Width, height, pixels per point, 1 when orthographic.
    size: vec4<f32>,
    // Depth offset of overlays (factor, addend), grid step, grid axis.
    overlay: vec4<f32>,
    // Shading (0 solid, 1 rendered, 2 wire), number of lights, strength of the light from all around, grid reach.
    mode: vec4<f32>,
    // The first shadow map of the surroundings and the number of looks from them; how far they are turned, 1
    // for once around; the look with which hair begins in this pass.
    sky: vec4<f32>,
    // Where light that went into a surface comes out: a direction, and distances in radii.
    scatter: vec4<f32>,
    reach: vec4<f32>,
    // What is behind everything, at the bottom and at the top. Size of a pixel at a distance of 1; the
    // number of passes in the sum.
    low: vec4<f32>,
    high: vec4<f32>,
    // How far this pass is shifted, in pixels; a number from 0 to 1, another one in each; how much thicker
    // strands are in shadow maps.
    chance: vec4<f32>,
    // How many passes a picture that moves is made of; 1 in the first pass since things moved; how much of
    // what is seen comes from the sum; 1 for a pass of the sum.
    flow: vec4<f32>,
    // For depth from the depth buffer: factor and addend, 1 when they are divided by.
    to_depth: vec4<f32>,
    // Exposure, show_hdri (1 or 0), hdri_rotation (turns), 0.
    tone: vec4<f32>,
    layers: array<Layer, 40>,
}

struct Object {
    world: mat4x4<f32>,
    // Where it was in the picture before.
    before: mat4x4<f32>,
    normal: mat3x4<f32>,
    // First entry in `slots`, number of slots, flags (1 editing, 2 selected, 4 active, 8 mirrored).
    info: vec4<u32>,
}

struct Material {
    // Linear colour, metallic.
    color: vec4<f32>,
    // Linear, multiplied by its strength; roughness.
    emission: vec4<f32>,
    // Subsurface scattering, its radius, depth of the relief, 1 for hair.
    soft: vec4<f32>,
    // One over the size of the relief; w = normal_strength.
    relief: vec4<f32>,
    // Clearcoat, clearcoat_roughness, transmission, ior.
    coat: vec4<f32>,
    // UV scale (xy) and offset (zw).
    uv_xform: vec4<f32>,
    // color_map, normal_map, roughness_map, metallic_map (-1 = none).
    maps0: vec4<i32>,
    // ao_map, alpha_map, emission_map, flags (bit 0 = color_srgb).
    maps1: vec4<i32>,
    // alpha, 0, 0, 0.
    extra: vec4<f32>,
}

struct Light {
    // Its middle (or the direction towards it); 0 point, 1 sun, 2 area, 3 spot.
    place: vec4<f32>,
    color: vec4<f32>,
    // Which way an area/spot shines. Half its size; for a sun how far it reaches at a distance of 1.
    aim: vec4<f32>,
    // Spot light [cos_outer, cos_inner, 0, 0].
    spot: vec4<f32>,
    // First shadow map; how many one look has: 0, 1, or 6 for the sides of a cube; the number of looks, each
    // from another point of the lamp.
    shadow: vec4<u32>,
}

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var<storage, read> objects: array<Object>;
@group(0) @binding(2) var<storage, read> materials: array<Material>;
@group(0) @binding(3) var<storage, read> slots: array<u32>;
@group(0) @binding(4) var<storage, read> lights: array<Light>;
@group(0) @binding(5) var tex_array: texture_2d_array<f32>;
@group(0) @binding(6) var tex_sampler: sampler;

struct Number { object: u32, a: u32, b: u32, c: u32 }
@group(1) @binding(0) var<uniform> number: Number;

const PI = 3.14159265;

fn encode(c: vec3<f32>) -> vec3<f32> {
    let x = clamp(c, vec3(0.0), vec3(1.0));
    return select(1.055 * pow(x, vec3(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3(0.0031308));
}

fn decode(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

fn brightness(c: vec3<f32>) -> f32 {
    return dot(c, vec3(0.2126, 0.7152, 0.0722));
}

// A direction from its place on a square.
fn unfold(e: vec2<f32>) -> vec3<f32> {
    let z = 1.0 - abs(e.x) - abs(e.y);
    let t = max(-z, 0.0);
    return normalize(vec3(e - select(vec2(-t), vec2(t), e >= vec2(0.0)), z));
}

fn to_eye(at: vec3<f32>) -> vec3<f32> {
    return normalize(select(g.eye.xyz - at, g.back.xyz, g.size.w > 0.5));
}

// Where something was in the picture before: its place on the screen, and how deep.
fn was_at(at: vec3<f32>) -> vec4<f32> {
    let p = vec4(at, 1.0);
    let c = g.before * p;
    return vec4(c.xy, c.w, max(dot(g.depth_before, p), 1e-3));
}

// What a pass of a rendered picture finds in each pixel. Light is worked out afterwards, once for each pixel,
// whatever the number of things that lie behind each other there.
struct Found {
    // For hair, which has its light already: without an upper limit, and how much of the pixel it covers.
    @location(0) light: vec4<f32>,
    // Which way to its place in the picture before; what was nearer than this had covered it there; and how
    // much of a mirror it is, 2 for a strand. That must not depend on the light of the pass, or dark passes
    // would count for more.
    @location(1) moved: vec4<f32>,
    // The normal of the shape and the one with the relief on it, colour and roughness, material and flags.
    @location(2) what: vec4<u32>,
}

const TO_LIGHT = 0x1000000u;
const TO_CHOOSE = 0x2000000u;

fn fold(n: vec3<f32>) -> vec2<f32> {
    let p = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
    return select((1.0 - abs(p.yx)) * select(vec2(-1.0), vec2(1.0), p >= vec2(0.0)), p, n.z >= 0.0);
}

// A surface to be lit, with baked AO (0..1) packed into the top 6 bits of `info`.
fn to_light_ao(n: vec3<f32>, fine: vec3<f32>, color: vec3<f32>, rough: f32, metal: f32, ao: f32, material: u32, clip: vec4<f32>) -> vec4<u32> {
    // Another rounding in each pass, so that soft gradients have no steps.
    let by = fract(52.9829189 * fract(dot(clip.xy + g.chance.z * 64.0, vec2(0.06711056, 0.00583715)))) - 0.5;
    let base = pack4x8unorm(vec4(sqrt(clamp(color, vec3(0.0), vec3(1.0))) + by / 255.0, clamp(rough, 0.0, 1.0)));
    let ao6 = u32(clamp(ao, 0.0, 1.0) * 63.0 + 0.5) << 26u;
    let info = ao6 | TO_LIGHT | (u32(clamp(metal, 0.0, 1.0) * 255.0 + 0.5) << 16u) | material;
    return vec4(pack2x16snorm(fold(n)), pack2x16snorm(fold(fine)), base, info);
}

fn to_light(n: vec3<f32>, fine: vec3<f32>, color: vec3<f32>, rough: f32, metal: f32, material: u32, clip: vec4<f32>) -> vec4<u32> {
    return to_light_ao(n, fine, color, rough, metal, 1.0, material, clip);
}

// Which way to where it was.
fn moved_by(clip: vec4<f32>, was: vec4<f32>, kind: f32) -> vec4<f32> {
    let now = (clip.xy - g.chance.xy) / g.size.xy;
    let then = vec2(was.x, -was.y) / was.z * 0.5 + 0.5;
    // Behind the eye there was nothing to see.
    return vec4(select(vec2(9.0), then - now, was.z > 1e-6), was.w, kind);
}

// Whether a place that is seen now was on the far side of its surface in the picture before.
fn turned_up(at: vec3<f32>, before: vec3<f32>, n: vec3<f32>, n_before: vec3<f32>) -> bool {
    return dot(n, to_eye(at)) > 0.0 && dot(n_before, g.eye_before.xyz - before * g.eye_before.w) <= 0.0;
}

// Lights that turn with the view, so every side reads.
fn solid(n: vec3<f32>, base: vec3<f32>) -> vec3<f32> {
    let vn = vec3(dot(n, g.right.xyz), dot(n, g.up.xyz), dot(n, g.back.xyz));
    let key = max(dot(vn, normalize(vec3(-0.35, 0.65, 0.68))), 0.0);
    let fill = max(dot(vn, normalize(vec3(0.85, 0.1, 0.5))), 0.0);
    let rim = max(dot(vn, normalize(vec3(0.2, -0.9, 0.3))), 0.0);
    let light = vec3(0.13) + key * vec3(0.80, 0.79, 0.77) + fill * vec3(0.17, 0.19, 0.23) + rim * vec3(0.06, 0.06, 0.07);
    let h = normalize(normalize(vec3(-0.35, 0.65, 0.68)) + vec3(0.0, 0.0, 1.0));
    return base * light + pow(max(dot(vn, h), 0.0), 40.0) * 0.10;
}

const CHOSEN = vec3<f32>(1.0, 0.55, 0.12);

// The whole screen, as one triangle.
struct Screen {
    @builtin(position) clip: vec4<f32>,
    @location(0) at: vec2<f32>,
}

@vertex
fn screen_vs(@builtin(vertex_index) k: u32) -> Screen {
    var out: Screen;
    out.at = vec2(f32((k << 1u) & 2u), f32(k & 2u)) * 2.0 - 1.0;
    out.clip = vec4(out.at, 0.0, 1.0);
    return out;
}

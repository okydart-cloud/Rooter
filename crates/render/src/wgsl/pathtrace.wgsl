// Progressive Multi-Bounce GPU Compute Path Tracer (Cycles-grade GI, reflections, glass refraction, PBR textures, HDRI).

const PI: f32 = 3.14159265;
const TWO_PI: f32 = 6.28318530;

struct Layer {
    matrix: mat4x4<f32>,
    eye: vec4<f32>,
    info: vec4<f32>,
    light: vec4<f32>,
}

struct Globals {
    matrix: mat4x4<f32>,
    inverse: mat4x4<f32>,
    before: mat4x4<f32>,
    depth_before: vec4<f32>,
    eye_before: vec4<f32>,
    eye: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    back: vec4<f32>,
    size: vec4<f32>,
    overlay: vec4<f32>,
    mode: vec4<f32>,
    sky: vec4<f32>,
    scatter: vec4<f32>,
    reach: vec4<f32>,
    low: vec4<f32>,
    high: vec4<f32>,
    chance: vec4<f32>,
    flow: vec4<f32>,
    to_depth: vec4<f32>,
    tone: vec4<f32>,
    layers: array<Layer, 40>,
}

struct Material {
    color: vec4<f32>,
    emission: vec4<f32>,
    soft: vec4<f32>,
    relief: vec4<f32>,
    coat: vec4<f32>,
    uv_xform: vec4<f32>,
    maps0: vec4<i32>,
    maps1: vec4<i32>,
    extra: vec4<f32>,
}

struct Light {
    place: vec4<f32>,
    color: vec4<f32>,
    aim: vec4<f32>,
    spot: vec4<f32>,
    shadow: vec4<u32>,
}

struct PtParams {
    size: vec4<u32>,
    info: vec4<u32>,
    sky: vec4<f32>,
}

struct PtNode {
    bmin: vec3<f32>,
    left_first: u32,
    bmax: vec3<f32>,
    tri_count: u32,
}

struct PtTri {
    v0: vec3<f32>,
    mat: u32,
    e1: vec3<f32>,
    n0: u32,
    e2: vec3<f32>,
    n1: u32,
    uv0: vec2<f32>,
    uv1: vec2<f32>,
    uv2: vec2<f32>,
    n2: u32,
    paint0: u32,
    paint1: u32,
    paint2: u32,
    _pad0: u32,
    _pad1: u32,
}

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(2) var<storage, read> materials: array<Material>;
@group(0) @binding(4) var<storage, read> lights: array<Light>;
@group(0) @binding(5) var tex_array: texture_2d_array<f32>;
@group(0) @binding(6) var tex_sampler: sampler;

@group(1) @binding(0) var<uniform> pt: PtParams;
@group(1) @binding(1) var<storage, read> bvh_nodes: array<PtNode>;
@group(1) @binding(2) var<storage, read> bvh_tris: array<PtTri>;
@group(1) @binding(3) var<storage, read_write> sums: array<vec4<f32>>;
@group(1) @binding(4) var sky_image: texture_2d<f32>;
@group(1) @binding(5) var sky_sampler: sampler;

// ---- RNG (PCG-32)

fn pcg_next(state: ptr<function, u32>) -> u32 {
    let old = *state;
    *state = old * 747796405u + 2891336453u;
    let word = ((old >> ((old >> 28u) + 4u)) ^ old) * 277803737u;
    return (word >> 22u) ^ word;
}

fn rand(state: ptr<function, u32>) -> f32 {
    return f32(pcg_next(state) >> 8u) * (1.0 / 16777216.0);
}

fn decode(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

fn unfold(e: vec2<f32>) -> vec3<f32> {
    let z = 1.0 - abs(e.x) - abs(e.y);
    let t = max(-z, 0.0);
    return normalize(vec3(e - select(vec2(-t), vec2(t), e >= vec2(0.0)), z));
}

fn make_basis(n: vec3<f32>) -> mat3x3<f32> {
    let up = select(vec3(1.0, 0.0, 0.0), vec3(0.0, 0.0, 1.0), abs(n.z) < 0.99);
    let t = normalize(cross(up, n));
    let b = cross(n, t);
    return mat3x3<f32>(t, b, n);
}

fn sample_sky(d: vec3<f32>) -> vec3<f32> {
    let uv = vec2(0.5 - atan2(d.y, d.x) / TWO_PI + pt.sky.y, acos(clamp(d.z, -1.0, 1.0)) / PI);
    return textureSampleLevel(sky_image, sky_sampler, uv, 0.0).rgb * pt.sky.x;
}

fn sample_tex(idx: i32, uv: vec2<f32>) -> vec4<f32> {
    let tuv = vec2(uv.x, 1.0 - uv.y);
    return textureSampleLevel(tex_array, tex_sampler, tuv, max(idx, 0), 0.0);
}

// ---- BVH Traversal

struct Hit {
    t: f32,
    u: f32,
    v: f32,
    tri: u32,
}

fn slab_hit(ro: vec3<f32>, inv_rd: vec3<f32>, bmin: vec3<f32>, bmax: vec3<f32>, t_max: f32) -> f32 {
    let t0 = (bmin - ro) * inv_rd;
    let t1 = (bmax - ro) * inv_rd;
    let tmin = max(max(min(t0.x, t1.x), min(t0.y, t1.y)), min(t0.z, t1.z));
    let tmax = min(min(max(t0.x, t1.x), max(t0.y, t1.y)), max(t0.z, t1.z));
    if (tmax >= max(tmin, 0.0) && tmin < t_max) {
        return max(tmin, 0.0);
    }
    return 1e30;
}

fn trace_closest(ro: vec3<f32>, rd: vec3<f32>) -> Hit {
    var best = Hit(1e30, 0.0, 0.0, 0xffffffffu);
    if (pt.size.w == 0u) { return best; }
    let inv_rd = vec3(
        select(1e30, 1.0 / rd.x, abs(rd.x) > 1e-8),
        select(1e30, 1.0 / rd.y, abs(rd.y) > 1e-8),
        select(1e30, 1.0 / rd.z, abs(rd.z) > 1e-8),
    );
    var stack: array<u32, 32>;
    var sp = 0u;
    var node_idx = 0u;
    loop {
        let node = bvh_nodes[node_idx];
        if (node.tri_count > 0u) {
            let end = node.left_first + node.tri_count;
            for (var i = node.left_first; i < end; i++) {
                let tri = bvh_tris[i];
                let pvec = cross(rd, tri.e2);
                let det = dot(tri.e1, pvec);
                if (abs(det) < 1e-9) { continue; }
                let inv_det = 1.0 / det;
                let tvec = ro - tri.v0;
                let u = dot(tvec, pvec) * inv_det;
                if (u < 0.0 || u > 1.0) { continue; }
                let qvec = cross(tvec, tri.e1);
                let v = dot(rd, qvec) * inv_det;
                if (v < 0.0 || u + v > 1.0) { continue; }
                let t = dot(tri.e2, qvec) * inv_det;
                if (t > 1e-4 && t < best.t) {
                    best = Hit(t, u, v, i);
                }
            }
            if (sp == 0u) { break; }
            sp -= 1u;
            node_idx = stack[sp];
        } else {
            let left = node.left_first;
            let right = left + 1u;
            let nl = bvh_nodes[left];
            let nr = bvh_nodes[right];
            let dl = slab_hit(ro, inv_rd, nl.bmin, nl.bmax, best.t);
            let dr = slab_hit(ro, inv_rd, nr.bmin, nr.bmax, best.t);
            let hit_l = dl < 1e29;
            let hit_r = dr < 1e29;
            if (hit_l && hit_r) {
                let near_child = select(right, left, dl <= dr);
                let far_child = select(left, right, dl <= dr);
                if (sp < 32u) {
                    stack[sp] = far_child;
                    sp += 1u;
                }
                node_idx = near_child;
            } else if (hit_l) {
                node_idx = left;
            } else if (hit_r) {
                node_idx = right;
            } else {
                if (sp == 0u) { break; }
                sp -= 1u;
                node_idx = stack[sp];
            }
        }
    }
    return best;
}

fn trace_occluded(ro: vec3<f32>, rd: vec3<f32>, t_max: f32) -> bool {
    if (pt.size.w == 0u) { return false; }
    let inv_rd = vec3(
        select(1e30, 1.0 / rd.x, abs(rd.x) > 1e-8),
        select(1e30, 1.0 / rd.y, abs(rd.y) > 1e-8),
        select(1e30, 1.0 / rd.z, abs(rd.z) > 1e-8),
    );
    var stack: array<u32, 32>;
    var sp = 0u;
    var node_idx = 0u;
    loop {
        let node = bvh_nodes[node_idx];
        if (node.tri_count > 0u) {
            let end = node.left_first + node.tri_count;
            for (var i = node.left_first; i < end; i++) {
                let tri = bvh_tris[i];
                let pvec = cross(rd, tri.e2);
                let det = dot(tri.e1, pvec);
                if (abs(det) < 1e-9) { continue; }
                let inv_det = 1.0 / det;
                let tvec = ro - tri.v0;
                let u = dot(tvec, pvec) * inv_det;
                if (u < 0.0 || u > 1.0) { continue; }
                let qvec = cross(tvec, tri.e1);
                let v = dot(rd, qvec) * inv_det;
                if (v < 0.0 || u + v > 1.0) { continue; }
                let t = dot(tri.e2, qvec) * inv_det;
                if (t > 1e-4 && t < t_max) {
                    // Transparent glass casts lighter shadows rather than pitch-black opaque shadow.
                    let m = materials[tri.mat];
                    if (m.coat.z < 0.5 && m.extra.x > 0.5) {
                        return true;
                    }
                }
            }
            if (sp == 0u) { break; }
            sp -= 1u;
            node_idx = stack[sp];
        } else {
            let left = node.left_first;
            let right = left + 1u;
            let nl = bvh_nodes[left];
            let nr = bvh_nodes[right];
            let hit_l = slab_hit(ro, inv_rd, nl.bmin, nl.bmax, t_max) < 1e29;
            let hit_r = slab_hit(ro, inv_rd, nr.bmin, nr.bmax, t_max) < 1e29;
            if (hit_l && hit_r) {
                if (sp < 32u) {
                    stack[sp] = right;
                    sp += 1u;
                }
                node_idx = left;
            } else if (hit_l) {
                node_idx = left;
            } else if (hit_r) {
                node_idx = right;
            } else {
                if (sp == 0u) { break; }
                sp -= 1u;
                node_idx = stack[sp];
            }
        }
    }
    return false;
}

// ---- Principled BSDF Helpers

fn fresnel_schlick(f0: vec3<f32>, cos_theta: f32) -> vec3<f32> {
    return f0 + (1.0 - f0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

fn fresnel_dielectric(cos_theta: f32, f0: f32) -> f32 {
    return f0 + (1.0 - f0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

fn eval_ggx_brdf(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, f0: vec3<f32>, rough: f32) -> vec3<f32> {
    let nl = dot(n, l);
    if (nl <= 0.0) { return vec3(0.0); }
    let h = normalize(l + v);
    let nv = max(dot(n, v), 1e-3);
    let nh = max(dot(n, h), 0.0);
    let a = max(rough * rough, 0.002);
    let a2 = a * a;
    let d_den = nh * nh * (a2 - 1.0) + 1.0;
    let d = a2 / (PI * d_den * d_den);
    let vis = 0.5 / (nl * sqrt(nv * nv * (1.0 - a2) + a2) + nv * sqrt(nl * nl * (1.0 - a2) + a2));
    return d * vis * nl * fresnel_schlick(f0, max(dot(v, h), 0.0));
}

fn sample_cosine_hemisphere(n: vec3<f32>, rng: ptr<function, u32>) -> vec3<f32> {
    let r1 = rand(rng);
    let r2 = rand(rng);
    let phi = TWO_PI * r1;
    let r = sqrt(r2);
    let local_dir = vec3(cos(phi) * r, sin(phi) * r, sqrt(max(1.0 - r2, 0.0)));
    return normalize(make_basis(n) * local_dir);
}

fn sample_ggx_half(n: vec3<f32>, rough: f32, rng: ptr<function, u32>) -> vec3<f32> {
    let a = max(rough * rough, 0.002);
    let r1 = rand(rng);
    let r2 = rand(rng);
    let phi = TWO_PI * r1;
    let cos_theta = sqrt(max((1.0 - r2) / (1.0 + (a * a - 1.0) * r2), 0.0));
    let sin_theta = sqrt(max(1.0 - cos_theta * cos_theta, 0.0));
    let local_h = vec3(cos(phi) * sin_theta, sin(phi) * sin_theta, cos_theta);
    return normalize(make_basis(n) * local_h);
}

fn sample_disk(rng: ptr<function, u32>) -> vec2<f32> {
    let r = sqrt(rand(rng));
    let a = TWO_PI * rand(rng);
    return vec2(cos(a) * r, sin(a) * r);
}

@compute @workgroup_size(8, 8, 1)
fn pathtrace_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = pt.size.x;
    let h = pt.size.y;
    if (gid.x >= w || gid.y >= h) { return; }

    let idx = gid.y * w + gid.x;
    let pass_idx = pt.size.z;
    let max_bounces = pt.info.z;

    var acc_rad = vec3(0.0);
    var acc_hit = 0.0;

    // 2 stratified sub-pixel samples per compute pass (256 spp across 128 passes!)
    for (var s = 0u; s < 2u; s++) {
        let sample_id = pass_idx * 2u + s;
        var rng = (gid.x * 1973u ^ gid.y * 9277u ^ (sample_id + 1u) * 26699u) | 1u;
        _ = pcg_next(&rng);

        let jitter = vec2((f32(s) + rand(&rng)) * 0.5, rand(&rng));
        let uv_scr = (vec2<f32>(gid.xy) + jitter) / vec2<f32>(f32(w), f32(h));
        let ndc = vec2(uv_scr.x * 2.0 - 1.0, 1.0 - uv_scr.y * 2.0);
        let near4 = g.inverse * vec4(ndc, 1.0, 1.0);
        let far4 = g.inverse * vec4(ndc, 1e-4, 1.0);
        var ro = near4.xyz / near4.w;
        var rd = normalize(far4.xyz / far4.w - ro);

        var radiance = vec3(0.0);
        var throughput = vec3(1.0);
        var hit_primary = 0.0;

        for (var bounce = 0u; bounce <= max_bounces; bounce++) {
        let hit = trace_closest(ro, rd);
        if (hit.tri == 0xffffffffu) {
            if (bounce == 0u) {
                if (pt.info.w > 0u) {
                    radiance += sample_sky(rd);
                    hit_primary = 1.0;
                }
            } else {
                let sky_add = throughput * sample_sky(rd);
                let sl = dot(sky_add, vec3(0.2126, 0.7152, 0.0722));
                radiance += select(sky_add, sky_add * (6.0 / sl), sl > 6.0);
            }
            break;
        }
        if (bounce == 0u) {
            hit_primary = 1.0;
        }

        let tri = bvh_tris[hit.tri];
        let m = materials[tri.mat];
        let b0 = 1.0 - hit.u - hit.v;
        let b1 = hit.u;
        let b2 = hit.v;
        let p = ro + rd * hit.t;

        let ng_raw = normalize(cross(tri.e1, tri.e2));
        let front = dot(rd, ng_raw) < 0.0;
        let ng = select(-ng_raw, ng_raw, front);

        var ns = normalize(
            unfold(unpack2x16snorm(tri.n0)) * b0
            + unfold(unpack2x16snorm(tri.n1)) * b1
            + unfold(unpack2x16snorm(tri.n2)) * b2
        );
        if (dot(ns, ng) < 0.0) { ns = -ns; }

        let uv_raw = tri.uv0 * b0 + tri.uv1 * b1 + tri.uv2 * b2;
        let uv = uv_raw * m.uv_xform.xy + m.uv_xform.zw;

        // Stochastic alpha cutout / opacity.
        var alpha = m.extra.x;
        if (m.maps1.y >= 0) {
            alpha *= sample_tex(m.maps1.y, uv).a;
        }
        if (alpha < 0.999 && rand(&rng) > alpha) {
            ro = p + rd * 1e-4;
            continue;
        }

        // Tangent-space normal map from triangle UV derivatives.
        if (m.maps0.y >= 0 && m.relief.w > 0.0) {
            let duv1 = (tri.uv1 - tri.uv0) * m.uv_xform.xy;
            let duv2 = (tri.uv2 - tri.uv0) * m.uv_xform.xy;
            let det = duv1.x * duv2.y - duv2.x * duv1.y;
            if (abs(det) > 1e-8) {
                let inv_det = 1.0 / det;
                let t_raw = (tri.e1 * duv2.y - tri.e2 * duv1.y) * inv_det;
                let b_raw = (tri.e2 * duv1.x - tri.e1 * duv2.x) * inv_det;
                let t_proj = t_raw - ns * dot(ns, t_raw);
                let b_proj = b_raw - ns * dot(ns, b_raw);
                if (dot(t_proj, t_proj) > 1e-10 && dot(b_proj, b_proj) > 1e-10) {
                    let t_ortho = normalize(t_proj);
                    let b_ortho = normalize(b_proj);
                    let nmap = sample_tex(m.maps0.y, uv).rgb * 2.0 - 1.0;
                    let strength = m.relief.w;
                    ns = normalize(t_ortho * (nmap.x * strength) - b_ortho * (nmap.y * strength) + ns * max(nmap.z, 0.01));
                    if (dot(ns, ng) < 0.0) { ns = ng; }
                }
            }
        }

        // Base colour + vertex paint + PBR texture maps.
        var base = m.color.rgb;
        if (m.maps0.x >= 0) {
            let s = sample_tex(m.maps0.x, uv).rgb;
            base *= select(s, decode(s), (m.maps1.w & 1) != 0);
        }
        let paint = unpack4x8unorm(tri.paint0) * b0 + unpack4x8unorm(tri.paint1) * b1 + unpack4x8unorm(tri.paint2) * b2;
        if (paint.a > 0.001) {
            base = mix(base, decode(paint.rgb), clamp(paint.a, 0.0, 1.0));
        }

        var rough = m.emission.w;
        if (m.maps0.z >= 0) {
            rough *= sample_tex(m.maps0.z, uv).r;
        }
        rough = clamp(rough, 0.008, 1.0);

        var metal = m.color.w;
        if (m.maps0.w >= 0) {
            metal *= sample_tex(m.maps0.w, uv).r;
        }
        metal = clamp(metal, 0.0, 1.0);

        var ao = 1.0;
        if (m.maps1.x >= 0) {
            ao = sample_tex(m.maps1.x, uv).r;
        }

        var emit = m.emission.rgb;
        if (m.maps1.z >= 0) {
            emit *= decode(sample_tex(m.maps1.z, uv).rgb);
        }
        let emit_add = throughput * emit;
        if (bounce > 0u) {
            let el = dot(emit_add, vec3(0.2126, 0.7152, 0.0722));
            radiance += select(emit_add, emit_add * (6.0 / el), el > 6.0);
        } else {
            radiance += emit_add;
        }

        let coat = m.coat.x;
        let coat_rough = clamp(m.coat.y, 0.02, 1.0);
        let transmission = m.coat.z;
        let ior = max(m.coat.w, 1.01);

        let v = -rd;
        let nv = max(dot(ns, v), 1e-3);
        let f0 = mix(vec3(0.04), base, metal);

        // ---- Direct lighting (Next Event Estimation) for non-pure-glass surfaces
        if (transmission < 0.95) {
            let light_count = pt.info.x;
            for (var li = 0u; li < light_count; li++) {
                let lamp = lights[li];
                var l_dir = vec3(0.0);
                var l_dist = 1e20;
                var l_power = vec3(0.0);
                let kind = lamp.place.w;

                if (kind == 1.0) {
                    // Sun light with soft angular disk.
                    let basis = make_basis(normalize(lamp.place.xyz));
                    let dk = sample_disk(&rng) * lamp.aim.w;
                    l_dir = normalize(basis * vec3(dk.x, dk.y, 1.0));
                    l_dist = 1e20;
                    l_power = lamp.color.rgb;
                } else {
                    var target_pos = lamp.place.xyz;
                    if (kind == 2.0) {
                        // Area softbox: jitter across rectangle perpendicular to aim.
                        let basis = make_basis(normalize(lamp.aim.xyz));
                        let jx = (rand(&rng) * 2.0 - 1.0) * lamp.aim.w;
                        let jy = (rand(&rng) * 2.0 - 1.0) * lamp.aim.w;
                        target_pos += basis[0] * jx + basis[1] * jy;
                    } else if (lamp.aim.w > 1e-4) {
                        // Point / Spot soft radius.
                        let basis = make_basis(normalize(lamp.place.xyz - p));
                        let dk = sample_disk(&rng) * lamp.aim.w;
                        target_pos += basis[0] * dk.x + basis[1] * dk.y;
                    }
                    let to = target_pos - p;
                    let d2 = max(dot(to, to), 1e-4);
                    l_dist = sqrt(d2);
                    l_dir = to / l_dist;
                    l_power = lamp.color.rgb / d2;
                    if (kind == 2.0) {
                        l_power *= max(dot(l_dir, -lamp.aim.xyz), 0.0);
                    } else if (kind == 3.0) {
                        let cos_a = dot(-l_dir, lamp.aim.xyz);
                        l_power *= smoothstep(lamp.spot.x, max(lamp.spot.y, lamp.spot.x + 1e-4), cos_a);
                    }
                }

                let nl = dot(ns, l_dir);
                if (nl <= 0.0 || max(l_power.r, max(l_power.g, l_power.b)) < 1e-5) {
                    continue;
                }
                if (!trace_occluded(p + ng * 1e-3, l_dir, l_dist - 2e-3)) {
                    let spec = eval_ggx_brdf(ns, v, l_dir, f0, rough);
                    let diff = base * (1.0 - metal) * (1.0 - transmission) * (nl / PI) * ao;
                    var brdf = diff + spec;
                    if (coat > 0.001) {
                        brdf += eval_ggx_brdf(ns, v, l_dir, vec3(0.04), coat_rough) * coat;
                    }
                    let direct_add = throughput * l_power * brdf;
                    if (bounce > 0u) {
                        let dl = dot(direct_add, vec3(0.2126, 0.7152, 0.0722));
                        radiance += select(direct_add, direct_add * (6.0 / dl), dl > 6.0);
                    } else {
                        radiance += direct_add;
                    }
                }
            }
        }

        // ---- BSDF Importance Sampling for next bounce
        if (transmission > 0.01) {
            let eta = select(ior, 1.0 / ior, front);
            let h_vec = select(sample_ggx_half(ns, rough, &rng), ns, rough < 0.03);
            let cos_i = max(dot(v, h_vec), 0.0);
            let f0_d = ((1.0 - ior) / (1.0 + ior)) * ((1.0 - ior) / (1.0 + ior));
            let fr = fresnel_dielectric(cos_i, f0_d);
            let refr = refract(rd, h_vec, eta);
            let tir = dot(refr, refr) < 1e-6;

            if (tir || rand(&rng) < fr) {
                rd = normalize(reflect(rd, h_vec));
                ro = p + ng * 1e-3;
            } else if (rand(&rng) < transmission) {
                rd = normalize(refr);
                ro = p - ng * 1e-3;
                // Subtle Beer-Lambert tint on glass entry.
                if (front) {
                    throughput *= mix(vec3(1.0), base, 0.45);
                }
            } else {
                rd = sample_cosine_hemisphere(ns, &rng);
                ro = p + ng * 1e-3;
                throughput *= base * ao;
            }
        } else {
            let p_coat = select(0.0, clamp(coat * max(fresnel_dielectric(nv, 0.04), 0.22), 0.15, 0.50), coat > 0.01);
            let f_avg = fresnel_schlick(f0, nv);
            let f_lum = max(f_avg.r, max(f_avg.g, f_avg.b));
            let gloss_boost = (1.0 - rough) * 0.55;
            let p_spec = clamp(max(mix(0.18 + 0.82 * f_lum, 1.0, metal), gloss_boost), 0.10, 0.98);
            let choice = rand(&rng);

            if (coat > 0.01 && choice < p_coat) {
                let h_vec = sample_ggx_half(ns, coat_rough, &rng);
                let wi = normalize(reflect(rd, h_vec));
                if (dot(wi, ng) <= 0.0) { break; }
                let vh = max(dot(v, h_vec), 1e-3);
                let fr = fresnel_dielectric(vh, 0.04);
                throughput *= vec3(coat * fr / max(p_coat, 1e-3));
                rd = wi;
                ro = p + ng * 1e-3;
            } else {
                let rem = max(1.0 - p_coat, 1e-3);
                let sub = (choice - p_coat) / rem;
                if (sub < p_spec) {
                    let h_vec = sample_ggx_half(ns, rough, &rng);
                    let wi = normalize(reflect(rd, h_vec));
                    if (dot(wi, ng) <= 0.0) { break; }
                    let vh = max(dot(v, h_vec), 1e-3);
                    let nh = max(dot(ns, h_vec), 1e-3);
                    let nl = max(dot(ns, wi), 1e-3);
                    let a = max(rough * rough, 0.002);
                    let a2 = a * a;
                    let g1 = 2.0 * nv / (nv + sqrt(a2 + (1.0 - a2) * nv * nv));
                    let g2 = 2.0 * nl / (nl + sqrt(a2 + (1.0 - a2) * nl * nl));
                    let weight = fresnel_schlick(f0, vh) * (g1 * g2 * vh / max(nv * nh, 1e-3));
                    throughput *= weight / max(p_spec * rem, 1e-3);
                    rd = wi;
                    ro = p + ng * 1e-3;
                } else {
                    let wi = sample_cosine_hemisphere(ns, &rng);
                    let kd = (1.0 - f_avg) * (1.0 - metal);
                    throughput *= base * kd * ao / max((1.0 - p_spec) * rem, 1e-3);
                    rd = wi;
                    ro = p + ng * 1e-3;
                }
            }
        }

        // Russian roulette after bounce 2.
        if (bounce >= 2u) {
            let surv = clamp(max(throughput.r, max(throughput.g, throughput.b)), 0.08, 0.95);
            if (rand(&rng) > surv) { break; }
            throughput /= surv;
        }
    }

        // Firefly clamping: keep highlights bright for AgX while suppressing outlier spikes.
        let lum = dot(radiance, vec3(0.2126, 0.7152, 0.0722));
        if (lum > 18.0) {
            radiance *= 18.0 / lum;
        }
        if (!(radiance.x >= 0.0 && radiance.x < 1e9 && radiance.y >= 0.0 && radiance.y < 1e9 && radiance.z >= 0.0 && radiance.z < 1e9)) {
            radiance = vec3(0.0);
        }
        acc_rad += max(radiance, vec3(0.0));
        acc_hit += hit_primary;
    }

    let sample_val = vec4(acc_rad * 0.5, acc_hit * 0.5);
    if (pass_idx == 0u) {
        sums[idx] = sample_val;
    } else {
        sums[idx] = sums[idx] + sample_val;
    }
}

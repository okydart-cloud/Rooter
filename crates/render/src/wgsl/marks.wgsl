// Lines and dots, as rectangles facing the screen.

struct Line {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    // Pixels from the middle of the line, half its width.
    @location(1) side: vec2<f32>,
}

fn nearer(p: vec4<f32>) -> vec4<f32> {
    return vec4(p.xy, p.z * g.overlay.x + g.overlay.y, p.w);
}

fn line_color(flags: u32, end: u32) -> vec4<f32> {
    switch (flags >> 4u) & 15u {
        case 1u: { return vec4(0.05, 0.05, 0.06, 0.75); }
        case 2u: { return vec4(0.93, 0.27, 0.32, 1.0); }
        case 3u: { return vec4(0.48, 0.78, 0.18, 1.0); }
        case 4u: { return vec4(0.25, 0.55, 0.96, 1.0); }
        case 5u: { return vec4(0.08, 0.08, 0.09, 0.95); }
        case 6u: { return vec4(1.0, 0.62, 0.20, 1.0); }
        case 7u: { return vec4(0.95, 0.95, 0.95, 0.9); }
        default: {}
    }
    if ((flags & 4u) != 0u || ((flags >> end) & 1u) != 0u) { return vec4(1.0, 0.58, 0.15, 1.0); }
    return vec4(0.03, 0.03, 0.04, 0.8);
}

@vertex
fn line_vs(
    @builtin(vertex_index) k: u32,
    @builtin(instance_index) i: u32,
    @location(0) a: vec3<f32>,
    @location(1) flags: u32,
    @location(2) b: vec3<f32>,
) -> Line {
    // The instance number counts edges, so the object comes in a uniform.
    let world = objects[number.object].world;
    var pa = g.matrix * (world * vec4(a, 1.0));
    var pb = g.matrix * (world * vec4(b, 1.0));
    // An end behind the eye comes forward to just before it.
    let limit = 1e-3;
    // Without surfaces there is no outline, so the edges of selected objects say it.
    let chosen = g.mode.x > 1.5 && (objects[number.object].info.z & 3u) == 2u;
    if (pa.w < limit && pb.w < limit) {
        var none: Line;
        none.clip = vec4(2.0, 2.0, 2.0, 1.0);
        return none;
    }
    if (pa.w < limit) { pa = mix(pa, pb, (limit - pa.w) / (pb.w - pa.w)); }
    if (pb.w < limit) { pb = mix(pb, pa, (limit - pb.w) / (pa.w - pb.w)); }
    let sa = pa.xy / pa.w * g.size.xy;
    let sb = pb.xy / pb.w * g.size.xy;
    var dir = sb - sa;
    dir = select(vec2(1.0, 0.0), normalize(dir), dot(dir, dir) > 1e-8);
    let across = vec2(-dir.y, dir.x);
    var half_width = 0.6 * g.size.z;
    if ((flags & 4u) != 0u || (flags >> 4u) >= 2u) { half_width = 0.95 * g.size.z; }
    let end = (k >> 1u) & 1u;
    let s = select(-1.0, 1.0, (k & 1u) == 1u) * (half_width + 1.0);
    let p = nearer(select(pa, pb, end == 1u));
    var out: Line;
    out.clip = vec4(p.xy + across * s * 2.0 / g.size.xy * p.w, p.z, p.w);
    out.color = select(line_color(flags, end), vec4(1.0, 0.60, 0.18, 0.95), chosen);
    out.side = vec2(s, half_width);
    return out;
}

@fragment
fn line_fs(in: Line) -> @location(0) vec4<f32> {
    let cover = clamp(in.side.y + 0.5 - abs(in.side.x), 0.0, 1.0);
    return vec4(in.color.rgb, in.color.a * cover);
}

struct Dot {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) at: vec2<f32>,
    @location(2) radius: f32,
}

@vertex
fn dot_vs(@builtin(vertex_index) k: u32, @location(0) pos: vec3<f32>, @location(1) selected: u32) -> Dot {
    let p = nearer(nearer(g.matrix * (objects[number.object].world * vec4(pos, 1.0))));
    let corner = vec2(select(-1.0, 1.0, (k & 1u) == 1u), select(-1.0, 1.0, (k & 2u) == 2u));
    var out: Dot;
    out.radius = select(2.2, 2.9, selected != 0u) * g.size.z;
    out.at = corner * (out.radius + 1.0);
    out.clip = vec4(p.xy + out.at * 2.0 / g.size.xy * p.w, p.z, p.w);
    out.color = select(vec4(0.02, 0.02, 0.03, 1.0), vec4(1.0, 0.62, 0.18, 1.0), selected != 0u);
    return out;
}

@fragment
fn dot_fs(in: Dot) -> @location(0) vec4<f32> {
    return vec4(in.color.rgb, in.color.a * clamp(in.radius + 0.5 - length(in.at), 0.0, 1.0));
}

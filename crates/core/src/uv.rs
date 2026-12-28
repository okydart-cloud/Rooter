//! UV unwrapping, projections, transforms, and UV-map storage on [`MeshData`].

use crate::mesh::{self, ix};
use crate::modifier::Axis;
use blenkernel::attribute_storage::{AttrData, AttrDomain, AttrValues, Attribute};
use bmesh::MeshData;
use glam::{Vec2, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::f32::consts::{PI, TAU};

pub const UV_MAP: &str = "UVMap";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UvMethod {
    /// Angle-based island unwrapping packed cleanly into [0, 1] without overlap (works on any mesh).
    #[default]
    Smart,
    /// Triplanar 6-direction cube projection (ideal for hard-surface architecture, cars, furniture).
    Box,
    /// Cylindrical wrap around `axis` (ideal for limbs, bottles, columns, tires).
    Cylinder,
    /// Spherical equirectangular wrap around `axis` (ideal for heads, eyeballs, planets).
    Sphere,
    /// Flat projection along `axis` (ideal for decals, walls, logos).
    Planar,
}

/// Writes per-corner UV coordinates into the active UV map (`UVMap`).
pub fn set_uvs(m: &mut MeshData, coords: Vec<[f32; 2]>) {
    let name = m.active_uv_map.clone().unwrap_or_else(|| UV_MAP.into());
    m.attributes.remove(&name);
    if coords.len() == m.corner_verts.len() {
        m.attributes.add(Attribute {
            name: name.clone(),
            domain: AttrDomain::Corner,
            data: AttrData::Array(AttrValues::Float2(Cow::Owned(coords))),
        });
        m.active_uv_map = Some(name);
    }
}

/// Computes UVs for a mesh and stores them in `UVMap`.
pub fn unwrap(m: &mut MeshData, method: UvMethod, scale: f32, margin: f32, axis: Axis) -> Result<String, String> {
    if m.faces_num() == 0 {
        return Err("the mesh has no faces to unwrap".into());
    }
    let scale = if scale.is_finite() && scale > 1e-6 { scale } else { 1.0 };
    let margin = margin.clamp(0.0, 0.25);
    let coords = match method {
        UvMethod::Smart => smart_project(m, margin),
        UvMethod::Box => box_project(m, scale),
        UvMethod::Cylinder => cylinder_project(m, axis, scale),
        UvMethod::Sphere => sphere_project(m, axis),
        UvMethod::Planar => planar_project(m, axis, scale),
    };
    let n = m.faces_num();
    set_uvs(m, coords);
    Ok(format!("unwrapped {n} faces ({method:?})"))
}

/// Scales, rotates (degrees around [0.5, 0.5]), and offsets existing UVs.
pub fn transform(m: &mut MeshData, scale: [f32; 2], rotate_deg: f32, offset: [f32; 2]) -> Result<String, String> {
    let mut coords = mesh::uvs(m)
        .map(Cow::into_owned)
        .ok_or("the mesh has no UV map yet; run uv_unwrap first")?;
    let (s, c) = rotate_deg.to_radians().sin_cos();
    for uv in &mut coords {
        let p = Vec2::new(uv[0] - 0.5, uv[1] - 0.5);
        let r = Vec2::new(p.x * c - p.y * s, p.x * s + p.y * c);
        uv[0] = r.x * scale[0] + 0.5 + offset[0];
        uv[1] = r.y * scale[1] + 0.5 + offset[1];
    }
    set_uvs(m, coords);
    Ok("transformed UV map".into())
}

fn axis_frame(axis: Axis) -> (Vec3, Vec3, Vec3) {
    match axis {
        Axis::X => (Vec3::Y, Vec3::Z, Vec3::X),
        Axis::Y => (Vec3::X, Vec3::Z, Vec3::Y),
        Axis::Z => (Vec3::X, Vec3::Y, Vec3::Z),
    }
}

fn box_project(m: &MeshData, scale: f32) -> Vec<[f32; 2]> {
    let normals = mesh::face_normals(m);
    let mut out = vec![[0.0; 2]; m.corner_verts.len()];
    for f in 0..m.faces_num() {
        let n = normals[f].abs();
        for c in m.face(f) {
            let p = m.positions[ix(m.corner_verts[c])];
            let uv = if n.z >= n.x && n.z >= n.y {
                [p[0], p[1]]
            } else if n.x >= n.y {
                [p[1], p[2]]
            } else {
                [p[0], p[2]]
            };
            out[c] = [uv[0] * scale, uv[1] * scale];
        }
    }
    out
}

fn planar_project(m: &MeshData, axis: Axis, scale: f32) -> Vec<[f32; 2]> {
    let (u_ax, v_ax, _) = axis_frame(axis);
    let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
    let pts: Vec<Vec2> = m
        .positions
        .iter()
        .map(|&p| {
            let p = Vec3::from_array(p);
            let q = Vec2::new(p.dot(u_ax), p.dot(v_ax));
            lo = lo.min(q);
            hi = hi.max(q);
            q
        })
        .collect();
    let span = (hi - lo).max(Vec2::splat(1e-6));
    let mut out = vec![[0.0; 2]; m.corner_verts.len()];
    for f in 0..m.faces_num() {
        for c in m.face(f) {
            let p = (pts[ix(m.corner_verts[c])] - lo) / span * scale;
            out[c] = [p.x, p.y];
        }
    }
    out
}

fn cylinder_project(m: &MeshData, axis: Axis, scale: f32) -> Vec<[f32; 2]> {
    let (u_ax, v_ax, z_ax) = axis_frame(axis);
    let (lo, hi) = mesh::bounds(m, glam::Mat4::IDENTITY).unwrap_or((Vec3::ZERO, Vec3::ONE));
    let center = (lo + hi) * 0.5;
    let z_min = lo.dot(z_ax).min(hi.dot(z_ax));
    let z_span = (hi.dot(z_ax) - lo.dot(z_ax)).abs().max(1e-6);
    let mut out = vec![[0.0; 2]; m.corner_verts.len()];
    for f in 0..m.faces_num() {
        let r = m.face(f);
        let mut us = Vec::with_capacity(r.len());
        let mut vs = Vec::with_capacity(r.len());
        for c in r.clone() {
            let p = Vec3::from_array(m.positions[ix(m.corner_verts[c])]) - center;
            let u = p.dot(v_ax).atan2(p.dot(u_ax)) / TAU + 0.5;
            let v = (Vec3::from_array(m.positions[ix(m.corner_verts[c])]).dot(z_ax) - z_min) / z_span;
            us.push(u);
            vs.push(v);
        }
        // Fix seam crossing so faces straddling u=0/1 wrap smoothly instead of streaking backward.
        let min_u = us.iter().copied().fold(f32::MAX, f32::min);
        let max_u = us.iter().copied().fold(f32::MIN, f32::max);
        if max_u - min_u > 0.5 {
            for u in &mut us {
                if *u < 0.5 {
                    *u += 1.0;
                }
            }
        }
        for (k, c) in r.enumerate() {
            out[c] = [us[k] * scale, vs[k] * scale];
        }
    }
    out
}

fn sphere_project(m: &MeshData, axis: Axis) -> Vec<[f32; 2]> {
    let (u_ax, v_ax, z_ax) = axis_frame(axis);
    let (lo, hi) = mesh::bounds(m, glam::Mat4::IDENTITY).unwrap_or((Vec3::ZERO, Vec3::ONE));
    let center = (lo + hi) * 0.5;
    let mut out = vec![[0.0; 2]; m.corner_verts.len()];
    for f in 0..m.faces_num() {
        let r = m.face(f);
        let mut us = Vec::with_capacity(r.len());
        let mut vs = Vec::with_capacity(r.len());
        for c in r.clone() {
            let d = (Vec3::from_array(m.positions[ix(m.corner_verts[c])]) - center).normalize_or(z_ax);
            let u = d.dot(v_ax).atan2(d.dot(u_ax)) / TAU + 0.5;
            let v = 1.0 - d.dot(z_ax).clamp(-1.0, 1.0).acos() / PI;
            us.push(u);
            vs.push(v);
        }
        let min_u = us.iter().copied().fold(f32::MAX, f32::min);
        let max_u = us.iter().copied().fold(f32::MIN, f32::max);
        if max_u - min_u > 0.5 {
            for u in &mut us {
                if *u < 0.5 {
                    *u += 1.0;
                }
            }
        }
        for (k, c) in r.enumerate() {
            out[c] = [us[k], vs[k]];
        }
    }
    out
}

/// Smart UV Project: groups adjacent faces with similar normals into clean islands,
/// projects each onto its average tangent plane, and shelf-packs all islands into `[0, 1]^2`.
fn smart_project(m: &MeshData, margin: f32) -> Vec<[f32; 2]> {
    let fn_count = m.faces_num();
    let normals = mesh::face_normals(m);
    let topo = crate::topo::Topo::new(m);
    let cos_limit = 66.0f32.to_radians().cos();

    // Flood-fill connected islands within the angle limit (matching Blender's Smart UV Project 66 deg).
    let mut visited = vec![false; fn_count];
    let mut islands: Vec<(Vec<usize>, Vec3)> = Vec::new();
    let mut queue = Vec::new();
    for start in 0..fn_count {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        let seed_n = normals[start];
        let mut faces = vec![start];
        let mut sum_n = seed_n;
        queue.clear();
        queue.push(start);
        while let Some(f) = queue.pop() {
            for c in m.face(f) {
                let e = ix(m.corner_edges[c]);
                for &nb in topo.edge_faces(e) {
                    let nb = nb as usize;
                    if !visited[nb] && normals[nb].dot(seed_n) >= cos_limit {
                        visited[nb] = true;
                        faces.push(nb);
                        sum_n += normals[nb];
                        queue.push(nb);
                    }
                }
            }
        }
        islands.push((faces, sum_n.normalize_or(Vec3::Z)));
    }

    // Project each island onto an orthonormal basis perpendicular to its mean normal.
    struct Island {
        corners: Vec<(usize, Vec2)>,
        size: Vec2,
    }
    let mut projected: Vec<Island> = islands
        .into_iter()
        .map(|(faces, n)| {
            let up = if n.z.abs() > 0.92 { Vec3::Y } else { Vec3::Z };
            let u_ax = up.cross(n).normalize_or(Vec3::X);
            let v_ax = n.cross(u_ax).normalize_or(Vec3::Y);
            let mut corners = Vec::new();
            let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
            for f in faces {
                for c in m.face(f) {
                    let p = Vec3::from_array(m.positions[ix(m.corner_verts[c])]);
                    let q = Vec2::new(p.dot(u_ax), p.dot(v_ax));
                    lo = lo.min(q);
                    hi = hi.max(q);
                    corners.push((c, q));
                }
            }
            for (_, q) in &mut corners {
                *q -= lo;
            }
            Island { corners, size: (hi - lo).max(Vec2::splat(1e-5)) }
        })
        .collect();

    // Sort tallest islands first for tight shelf packing.
    projected.sort_by(|a, b| b.size.y.total_cmp(&a.size.y));

    let total_area: f32 = projected.iter().map(|i| i.size.x * i.size.y).sum();
    let max_w: f32 = projected.iter().map(|i| i.size.x).fold(1e-5, f32::max);
    let target_w = (total_area.sqrt() * 1.18).max(max_w);
    let pad = target_w * margin.clamp(0.002, 0.05);

    let (mut cursor_x, mut cursor_y, mut row_h) = (pad, pad, 0.0f32);
    let mut placed: Vec<(Vec2, usize)> = Vec::with_capacity(projected.len());
    let mut max_x = pad;
    for (idx, isl) in projected.iter().enumerate() {
        if cursor_x + isl.size.x + pad > target_w && cursor_x > pad {
            cursor_x = pad;
            cursor_y += row_h + pad;
            row_h = 0.0;
        }
        placed.push((Vec2::new(cursor_x, cursor_y), idx));
        cursor_x += isl.size.x + pad;
        max_x = max_x.max(cursor_x);
        row_h = row_h.max(isl.size.y);
    }
    let total_h = (cursor_y + row_h + pad).max(1e-5);
    let norm = max_x.max(total_h);

    let mut out = vec![[0.0; 2]; m.corner_verts.len()];
    for (origin, idx) in placed {
        for &(c, q) in &projected[idx].corners {
            let p = (origin + q) / norm;
            out[c] = [p.x.clamp(0.0, 1.0), p.y.clamp(0.0, 1.0)];
        }
    }
    out
}

/// Finds the barycentric UV on a mesh nearest to a local 3D point (for 3D brush -> 2D texture painting).
#[must_use]
pub fn nearest_uv(m: &MeshData, local_pt: Vec3) -> Option<[f32; 2]> {
    let uv = mesh::uvs(m)?;
    let mut best_d2 = f32::MAX;
    let mut best_uv = None;
    for f in 0..m.faces_num() {
        let r = m.face(f);
        if r.len() < 3 {
            continue;
        }
        let c0 = r.start;
        let a = Vec3::from_array(m.positions[ix(m.corner_verts[c0])]);
        let uva = Vec2::from_array(uv[c0]);
        for k in 1..r.len() - 1 {
            let c1 = c0 + k;
            let c2 = c0 + k + 1;
            let b = Vec3::from_array(m.positions[ix(m.corner_verts[c1])]);
            let c = Vec3::from_array(m.positions[ix(m.corner_verts[c2])]);
            let (pt, w) = closest_on_triangle(local_pt, a, b, c);
            let d2 = pt.distance_squared(local_pt);
            if d2 < best_d2 {
                best_d2 = d2;
                let uvb = Vec2::from_array(uv[c1]);
                let uvc = Vec2::from_array(uv[c2]);
                let p_uv = uva * w[0] + uvb * w[1] + uvc * w[2];
                best_uv = Some([p_uv.x, p_uv.y]);
            }
        }
    }
    best_uv
}

fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (Vec3, [f32; 3]) {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3).max(1e-12);
        return (a + ab * v, [1.0 - v, v, 0.0]);
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6).max(1e-12);
        return (a + ac * w, [1.0 - w, 0.0, w]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6)).max(1e-12);
        return (b + (c - b) * w, [0.0, 1.0 - w, w]);
    }
    let denom = 1.0 / (va + vb + vc).max(1e-12);
    let v = vb * denom;
    let w = vc * denom;
    let u = 1.0 - v - w;
    (a * u + b * v + c * w, [u, v, w])
}

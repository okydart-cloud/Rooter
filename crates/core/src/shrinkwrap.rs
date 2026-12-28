//! Precision spatial queries (scene raycast, closest surface point) and Shrinkwrap surface conforming.

use crate::camera::Ray;
use crate::mesh::{self, ix};
use crate::modifier::evaluate;
use crate::scene::Scene;
use bmesh::MeshData;
use glam::{Mat3, Mat4, Vec3};
use rayon::prelude::*;

/// Result of a precision raycast against the scene.
#[derive(Clone, Debug)]
pub struct RayHit {
    pub object: String,
    pub point: Vec3,
    pub normal: Vec3,
    pub distance: f32,
    pub face: u32,
}

/// Casts a world-space ray against all visible meshes in the scene (with evaluated modifiers).
#[must_use]
pub fn raycast_scene(scene: &Scene, origin: Vec3, direction: Vec3, ignore: Option<&str>) -> Option<RayHit> {
    let dir = direction.try_normalize()?;
    let ray = Ray { from: origin, dir };
    let mut best: Option<RayHit> = None;
    for o in scene.objects.iter().filter(|o| scene.is_shown(o)) {
        if ignore.is_some_and(|ig| ig == o.name) {
            continue;
        }
        let Some(eval) = evaluate(scene, o.id, usize::MAX) else { continue };
        let m = &eval.mesh;
        if m.faces_num() == 0 {
            continue;
        }
        let world = scene.world(o);
        if let Some(hit) = crate::pick::raycast(m, world, ray) {
            if best.as_ref().is_none_or(|b| hit.distance < b.distance) {
                let fn_local = face_normal_local(m, hit.face as usize);
                let nmat = Mat3::from_mat4(world);
                let nmat = if nmat.determinant().abs() > 1e-20 { nmat.inverse().transpose() } else { nmat };
                let world_n = (nmat * fn_local).normalize_or(Vec3::Z);
                best = Some(RayHit {
                    object: o.name.clone(),
                    point: origin + dir * hit.distance,
                    normal: world_n,
                    distance: hit.distance,
                    face: hit.face,
                });
            }
        }
    }
    best
}

fn face_normal_local(m: &MeshData, f: usize) -> Vec3 {
    let r = m.face(f);
    if r.len() < 3 {
        return Vec3::Z;
    }
    let a = Vec3::from_array(m.positions[ix(m.corner_verts[r.start])]);
    let b = Vec3::from_array(m.positions[ix(m.corner_verts[r.start + 1])]);
    let c = Vec3::from_array(m.positions[ix(m.corner_verts[r.start + 2])]);
    (b - a).cross(c - a).normalize_or(Vec3::Z)
}

/// Closest point and outward normal on `target` (in world space) to a world point `p`.
#[must_use]
pub fn closest_surface_point(target: &MeshData, target_world: Mat4, p_world: Vec3) -> Option<(Vec3, Vec3, f32)> {
    if target.faces_num() == 0 {
        return None;
    }
    let inv = target_world.inverse();
    let p_local = inv.transform_point3(p_world);
    let mut best_d2 = f32::MAX;
    let mut best_pt = Vec3::ZERO;
    let mut best_n = Vec3::Z;
    for f in 0..target.faces_num() {
        let r = target.face(f);
        if r.len() < 3 {
            continue;
        }
        let a = Vec3::from_array(target.positions[ix(target.corner_verts[r.start])]);
        for k in 1..r.len() - 1 {
            let b = Vec3::from_array(target.positions[ix(target.corner_verts[r.start + k])]);
            let c = Vec3::from_array(target.positions[ix(target.corner_verts[r.start + k + 1])]);
            let q = closest_point_on_tri(p_local, a, b, c);
            let d2 = q.distance_squared(p_local);
            if d2 < best_d2 {
                best_d2 = d2;
                best_pt = q;
                best_n = (b - a).cross(c - a).normalize_or(Vec3::Z);
            }
        }
    }
    let world_pt = target_world.transform_point3(best_pt);
    let nmat = Mat3::from_mat4(target_world);
    let nmat = if nmat.determinant().abs() > 1e-20 { nmat.inverse().transpose() } else { nmat };
    let world_n = (nmat * best_n).normalize_or(Vec3::Z);
    Some((world_pt, world_n, world_pt.distance(p_world)))
}

/// Conforms vertices of `mesh` onto `target`'s exact surface (nearest point or directional ray projection),
/// offset by `offset` along the target surface normal.
pub fn shrinkwrap_mesh(
    m: &mut MeshData,
    mesh_world: Mat4,
    target: &MeshData,
    target_world: Mat4,
    offset: f32,
    project_dir: Option<Vec3>,
    strength: f32,
    only_selected: bool,
) -> usize {
    if target.faces_num() == 0 || m.positions.is_empty() {
        return 0;
    }
    let sel = if only_selected { mesh::Selection::of(m).verts } else { Vec::new() };
    let has_sel = only_selected && sel.contains(&true);
    let to_local = mesh_world.inverse();
    let strength = strength.clamp(0.0, 1.0);
    let proj = project_dir.and_then(|d| d.try_normalize());
    let target_inv = target_world.inverse();
    let target_nmat = {
        let nm = Mat3::from_mat4(target_world);
        if nm.determinant().abs() > 1e-20 { nm.inverse().transpose() } else { nm }
    };

    // Precompute triangles of target in target-local space for fast parallel queries.
    let mut tris: Vec<([Vec3; 3], Vec3)> = Vec::with_capacity(target.faces_num() * 2);
    for f in 0..target.faces_num() {
        let r = target.face(f);
        if r.len() < 3 {
            continue;
        }
        let a = Vec3::from_array(target.positions[ix(target.corner_verts[r.start])]);
        for k in 1..r.len() - 1 {
            let b = Vec3::from_array(target.positions[ix(target.corner_verts[r.start + k])]);
            let c = Vec3::from_array(target.positions[ix(target.corner_verts[r.start + k + 1])]);
            let n = (b - a).cross(c - a).normalize_or(Vec3::Z);
            tris.push(([a, b, c], n));
        }
    }

    let moved: Vec<Option<[f32; 3]>> = m
        .positions
        .par_iter()
        .enumerate()
        .map(|(vi, &pos)| {
            if has_sel && !sel.get(vi).copied().unwrap_or(false) {
                return None;
            }
            let pw = mesh_world.transform_point3(Vec3::from_array(pos));
            let hit_world = if let Some(dir) = proj {
                // Bidirectional raycast along `dir` (tries +dir then -dir, takes closer hit).
                let try_ray = |d: Vec3| -> Option<(f32, Vec3, Vec3)> {
                    let h = crate::pick::raycast(target, target_world, Ray { from: pw - d * 1e-4, dir: d })?;
                    let n = (target_nmat * face_normal_local(target, h.face as usize)).normalize_or(Vec3::Z);
                    Some((h.distance, pw - d * 1e-4 + d * h.distance, n))
                };
                match (try_ray(dir), try_ray(-dir)) {
                    (Some(a), Some(b)) => Some(if a.0 <= b.0 { (a.1, a.2) } else { (b.1, b.2) }),
                    (Some(a), None) => Some((a.1, a.2)),
                    (None, Some(b)) => Some((b.1, b.2)),
                    (None, None) => None,
                }
            } else {
                let pl = target_inv.transform_point3(pw);
                let mut best_d2 = f32::MAX;
                let mut best_q = Vec3::ZERO;
                let mut best_n = Vec3::Z;
                for ([a, b, c], n) in &tris {
                    let q = closest_point_on_tri(pl, *a, *b, *c);
                    let d2 = q.distance_squared(pl);
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best_q = q;
                        best_n = *n;
                    }
                }
                Some((target_world.transform_point3(best_q), (target_nmat * best_n).normalize_or(Vec3::Z)))
            };
            let (surf_w, n_w) = hit_world?;
            let goal_w = surf_w + n_w * offset;
            let blended = pw.lerp(goal_w, strength);
            Some(to_local.transform_point3(blended).to_array())
        })
        .collect();

    let mut count = 0;
    for (p, new_p) in m.positions.iter_mut().zip(moved) {
        if let Some(np) = new_p {
            *p = np;
            count += 1;
        }
    }
    count
}

fn closest_point_on_tri(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3).max(1e-12);
        return a + ab * v;
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6).max(1e-12);
        return a + ac * w;
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6)).max(1e-12);
        return b + (c - b) * w;
    }
    let denom = 1.0 / (va + vb + vc).max(1e-12);
    let v = vb * denom;
    let w = vc * denom;
    a + ab * v + ac * w
}

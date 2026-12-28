//! Precision smooth curves (Catmull-Rom / Bezier), sweep-along-path, and multi-profile lofting
//! with automatic parallel-transport framing and clean cylindrical/grid UVs.

use crate::mesh;
use bmesh::MeshData;
use glam::{Vec2, Vec3};
use std::f32::consts::TAU;

/// Evaluates a smooth Catmull-Rom spline through `points` with `subdivisions` steps per segment.
#[must_use]
pub fn sample_catmull_rom(points: &[[f32; 3]], subdivisions: u32, closed: bool) -> Vec<Vec3> {
    let n = points.len();
    if n < 2 {
        return points.iter().map(|&p| Vec3::from_array(p)).collect();
    }
    let steps = subdivisions.clamp(1, 64) as usize;
    let pts: Vec<Vec3> = points.iter().map(|&p| Vec3::from_array(p)).collect();
    let segs = if closed { n } else { n - 1 };
    let at = |i: isize| -> Vec3 {
        if closed {
            pts[i.rem_euclid(n as isize) as usize]
        } else {
            pts[i.clamp(0, n as isize - 1) as usize]
        }
    };
    let mut out = Vec::with_capacity(segs * steps + 1);
    for s in 0..segs {
        let p0 = at(s as isize - 1);
        let p1 = at(s as isize);
        let p2 = at(s as isize + 1);
        let p3 = at(s as isize + 2);
        let k_end = if !closed && s == segs - 1 { steps + 1 } else { steps };
        for k in 0..k_end {
            let t = k as f32 / steps as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let pos = 0.5
                * ((2.0 * p1)
                    + (-p0 + p2) * t
                    + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                    + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3);
            out.push(pos);
        }
    }
    out
}

/// Sweeps a circular or custom 2D profile cleanly along a 3D spline using twist-free parallel transport frames.
pub fn sweep(
    control_points: &[[f32; 3]],
    profile: Option<&[[f32; 2]]>,
    radius: f32,
    sides: u32,
    subdivisions: u32,
    closed_path: bool,
    taper: f32,
    cap: bool,
) -> Result<MeshData, String> {
    if control_points.len() < 2 {
        return Err("sweep needs at least 2 path points".into());
    }
    if !(radius.is_finite() && radius > 0.0) {
        return Err("radius must be above 0".into());
    }
    let path = sample_catmull_rom(control_points, subdivisions, closed_path);
    let n_path = path.len();
    if n_path < 2 {
        return Err("sweep path is too short".into());
    }

    // Build 2D cross-section loop.
    let ring_2d: Vec<Vec2> = match profile {
        Some(p) if p.len() >= 3 => p.iter().map(|&q| Vec2::from_array(q)).collect(),
        _ => {
            let m = sides.clamp(3, 128) as usize;
            (0..m)
                .map(|j| {
                    let a = j as f32 / m as f32 * TAU;
                    Vec2::new(a.cos() * radius, a.sin() * radius)
                })
                .collect()
        }
    };
    let m = ring_2d.len();

    // Compute tangents & twist-free Bishop (parallel-transport) frames along path.
    let mut tangents = Vec::with_capacity(n_path);
    for i in 0..n_path {
        let prev = if i == 0 {
            if closed_path { path[n_path - 1] } else { path[0] }
        } else {
            path[i - 1]
        };
        let next = if i + 1 == n_path {
            if closed_path { path[0] } else { path[n_path - 1] }
        } else {
            path[i + 1]
        };
        tangents.push((next - prev).normalize_or(Vec3::Z));
    }

    let mut rights = Vec::with_capacity(n_path);
    let mut ups = Vec::with_capacity(n_path);
    let t0 = tangents[0];
    let ref_up = if t0.z.abs() > 0.92 { Vec3::X } else { Vec3::Z };
    let mut r = t0.cross(ref_up).normalize_or(Vec3::X);
    let mut u = t0.cross(r).normalize_or(Vec3::Y);
    rights.push(r);
    ups.push(u);
    for i in 1..n_path {
        let q = glam::Quat::from_rotation_arc(tangents[i - 1], tangents[i]);
        r = (q * r).normalize_or(r);
        // Re-orthogonalize against current tangent (right-handed frame: r x u = +tangent).
        r = (r - tangents[i] * r.dot(tangents[i])).normalize_or(r);
        u = tangents[i].cross(r).normalize_or(u);
        rights.push(r);
        ups.push(u);
    }

    // Arc lengths for distortion-free V texture coordinates.
    let mut arc = vec![0.0f32; n_path];
    for i in 1..n_path {
        arc[i] = arc[i - 1] + path[i].distance(path[i - 1]);
    }
    let total_len = arc.last().copied().unwrap_or(1.0).max(1e-5);

    let mut verts: Vec<[f32; 3]> = Vec::with_capacity(n_path * m);
    for i in 0..n_path {
        let frac = i as f32 / (n_path - 1).max(1) as f32;
        let sc = (1.0 + (taper - 1.0) * frac).max(0.01);
        for q in &ring_2d {
            let p = path[i] + rights[i] * (q.x * sc) + ups[i] * (q.y * sc);
            verts.push(p.to_array());
        }
    }

    let mut faces: Vec<Vec<u32>> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let seg_count = if closed_path { n_path } else { n_path - 1 };
    for i in 0..seg_count {
        let i_next = (i + 1) % n_path;
        let b0 = (i * m) as u32;
        let b1 = (i_next * m) as u32;
        let v0 = arc[i] / total_len;
        let v1 = if i_next == 0 { 1.0 } else { arc[i_next] / total_len };
        for j in 0..m {
            let jn = (j + 1) % m;
            let u0 = j as f32 / m as f32;
            let u1 = (j + 1) as f32 / m as f32;
            faces.push(vec![b0 + j as u32, b0 + jn as u32, b1 + jn as u32, b1 + j as u32]);
            uvs.extend([[u0, v0], [u1, v0], [u1, v1], [u0, v1]]);
        }
    }

    if cap && !closed_path && m >= 3 {
        // Start cap (reversed) and end cap as clean polygons.
        let start_face: Vec<u32> = (0..m as u32).rev().collect();
        for &idx in &start_face {
            let p = ring_2d[idx as usize];
            uvs.push([0.5 + p.x / (radius * 2.0), 0.5 + p.y / (radius * 2.0)]);
        }
        faces.push(start_face);
        let last_base = ((n_path - 1) * m) as u32;
        let end_face: Vec<u32> = (0..m as u32).map(|k| last_base + k).collect();
        for k in 0..m {
            let p = ring_2d[k];
            uvs.push([0.5 + p.x / (radius * 2.0), 0.5 + p.y / (radius * 2.0)]);
        }
        faces.push(end_face);
    }

    let mut out = mesh::from_faces(verts, &faces)?;
    crate::uv::set_uvs(&mut out, uvs);
    mesh::set_flat(&mut out, false);
    mesh::set_sharp_by_angle(&mut out, Some(45.0));
    Ok(out)
}

/// Lofts a clean all-quad skin across a sequence of 3D cross-section rings (auto-resampling rings if counts differ).
pub fn loft(profiles: &[Vec<[f32; 3]>], closed_loop: bool, cap: bool) -> Result<MeshData, String> {
    if profiles.len() < 2 {
        return Err("loft needs at least 2 cross-section profiles".into());
    }
    let target_m = profiles.iter().map(Vec::len).max().unwrap_or(0);
    if target_m < 3 {
        return Err("each loft profile needs at least 3 points".into());
    }

    let resample = |ring: &[[f32; 3]], count: usize| -> Vec<Vec3> {
        let pts: Vec<Vec3> = ring.iter().map(|&p| Vec3::from_array(p)).collect();
        if pts.len() == count {
            return pts;
        }
        let n = pts.len();
        (0..count)
            .map(|i| {
                let f = i as f32 / count as f32 * n as f32;
                let a = f.floor() as usize % n;
                let b = (a + 1) % n;
                pts[a].lerp(pts[b], f.fract())
            })
            .collect()
    };

    let rings: Vec<Vec<Vec3>> = profiles.iter().map(|r| resample(r, target_m)).collect();
    let n_rings = rings.len();
    let mut verts = Vec::with_capacity(n_rings * target_m);
    for r in &rings {
        for p in r {
            verts.push(p.to_array());
        }
    }

    let mut faces = Vec::new();
    let mut uvs = Vec::new();
    let segs = if closed_loop { n_rings } else { n_rings - 1 };
    for i in 0..segs {
        let inx = (i + 1) % n_rings;
        let b0 = (i * target_m) as u32;
        let b1 = (inx * target_m) as u32;
        let v0 = i as f32 / segs as f32;
        let v1 = (i + 1) as f32 / segs as f32;
        for j in 0..target_m {
            let jn = (j + 1) % target_m;
            let u0 = j as f32 / target_m as f32;
            let u1 = (j + 1) as f32 / target_m as f32;
            faces.push(vec![b0 + j as u32, b0 + jn as u32, b1 + jn as u32, b1 + j as u32]);
            uvs.extend([[u0, v0], [u1, v0], [u1, v1], [u0, v1]]);
        }
    }

    if cap && !closed_loop {
        let start_f: Vec<u32> = (0..target_m as u32).rev().collect();
        for _ in &start_f {
            uvs.push([0.5, 0.0]);
        }
        faces.push(start_f);
        let last = ((n_rings - 1) * target_m) as u32;
        let end_f: Vec<u32> = (0..target_m as u32).map(|k| last + k).collect();
        for _ in &end_f {
            uvs.push([0.5, 1.0]);
        }
        faces.push(end_f);
    }

    let mut out = mesh::from_faces(verts, &faces)?;
    crate::uv::set_uvs(&mut out, uvs);
    mesh::set_flat(&mut out, false);
    mesh::set_sharp_by_angle(&mut out, Some(45.0));
    Ok(out)
}

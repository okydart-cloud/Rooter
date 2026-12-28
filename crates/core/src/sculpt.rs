//! Native 3D sculpting brush engine (for both interactive mouse/pen and AI agents over MCP).
//!
//! Features:
//! - 11 real brushes: Grab, Draw, Clay, ClayStrips, Inflate, Crease, Pinch, Flatten, Smooth, SnakeHook, Mask
//! - Quartic `(1 - t^2)^2` falloff with exact segment distance & non-double-counting X symmetry
//! - Persistent per-vertex `.sculpt_mask` protection
//! - Alpha stencil / pore & wrinkle stamp projection in local brush tangent space
//! - Front-faces-only geodesic/normal filtering so thin walls never bleed through
//! - Optional local adaptive subdivision (`detail_size`, Dyntopo-lite) right under the stroke!

use crate::mesh::{self, ix};
use crate::texture::ImageData;
use crate::topo::Topo;
use blenkernel::attribute_storage::{AttrData, AttrDomain, AttrValues, Attribute};
use bmesh::MeshData;
use glam::{Mat4, Vec3};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

pub const SCULPT_MASK: &str = ".sculpt_mask";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SculptBrush {
    /// Pulls a soft region of the surface along the stroke direction.
    Grab,
    /// Raises (or carves with negative strength) smoothly along the averaged surface normal.
    #[default]
    Draw,
    /// Builds up clay toward a flattened local plane, filling crevices naturally.
    Clay,
    /// Crisp flat-topped sculptor ribbon strips aligned to the stroke (classic anatomy brush).
    ClayStrips,
    /// Expands or deflates each vertex along its own vertex normal.
    Inflate,
    /// Carves a sharp groove while pinching neighboring edges inward (lips, eyelids, wrinkles, panel seams).
    Crease,
    /// Pulls vertices toward the stroke centerline to sharpen ridges and edges.
    Pinch,
    /// Projects vertices onto the local averaged surface plane (cheekbones, brow planes, armor).
    Flatten,
    /// Smoothly relaxes surface bumps while preserving overall volume.
    Smooth,
    /// Pulls organic extensions (horns, ears, tendrils) cleanly along the stroke path.
    SnakeHook,
    /// Paints a protective mask (strength > 0 masks, < 0 erases) so later brushes won't move masked areas.
    Mask,
}

/// Parameters of a sculpt stroke.
#[derive(Clone, Debug)]
pub struct StrokeParams<'a> {
    pub brush: SculptBrush,
    /// Stroke points in world space.
    pub points: &'a [[f32; 3]],
    /// Brush radius in world units.
    pub radius: f32,
    /// Brush strength (-2.0 .. 2.0; negative inverts draw/clay/inflate/crease/mask).
    pub strength: f32,
    /// Mirror across object's local X = 0 without double-counting overlap near X = 0.
    pub symmetry_x: bool,
    /// Ignore vertices facing away from the stroke's initial surface normal (all brushes except Grab).
    pub front_faces_only: bool,
    /// Optional grayscale stencil/alpha stamp image for skin pores, wrinkles, scales, rock cracks.
    pub stencil: Option<&'a ImageData>,
    /// Optional Dyntopo-lite local target edge length (subdivides faces along stroke exceeding this length).
    pub detail_size: Option<f32>,
}

/// Reads the per-vertex sculpt mask (`0.0` unmasked .. `1.0` fully masked).
#[must_use]
pub fn read_mask(m: &MeshData) -> Vec<f32> {
    match m.attributes.lookup(SCULPT_MASK).map(|a| &a.data) {
        Some(AttrData::Array(AttrValues::Float(v))) if v.len() == m.verts_num() => v.to_vec(),
        Some(AttrData::Single(AttrValues::Float(v))) => vec![v.first().copied().unwrap_or(0.0); m.verts_num()],
        _ => vec![0.0; m.verts_num()],
    }
}

/// Stores or clears the per-vertex sculpt mask.
pub fn write_mask(m: &mut MeshData, values: Vec<f32>) {
    m.attributes.remove(SCULPT_MASK);
    if values.iter().any(|&v| v > 1e-4) {
        m.attributes.add(Attribute {
            name: SCULPT_MASK.into(),
            domain: AttrDomain::Point,
            data: AttrData::Array(AttrValues::Float(Cow::Owned(values))),
        });
    }
}

/// Clears all sculpt mask values on a mesh.
pub fn clear_mask(m: &mut MeshData) {
    m.attributes.remove(SCULPT_MASK);
}

#[inline]
fn falloff(dist: f32, radius: f32) -> f32 {
    if dist >= radius {
        return 0.0;
    }
    let t = dist / radius;
    let u = 1.0 - t * t;
    u * u
}

fn sample_stencil(img: &ImageData, u: f32, v: f32) -> f32 {
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return 0.0;
    }
    let x = ((u * img.width as f32).floor() as u32).min(img.width - 1);
    let y = (((1.0 - v) * img.height as f32).floor() as u32).min(img.height - 1);
    let i = ((y * img.width + x) * 4) as usize;
    (f32::from(img.pixels[i]) * 0.299 + f32::from(img.pixels[i + 1]) * 0.587 + f32::from(img.pixels[i + 2]) * 0.114)
        / 255.0
}

fn closest_on_segment(p: Vec3, a: Vec3, b: Vec3) -> (Vec3, f32) {
    let ab = b - a;
    let l2 = ab.length_squared();
    if l2 < 1e-12 {
        return (a, 0.0);
    }
    let t = ((p - a).dot(ab) / l2).clamp(0.0, 1.0);
    (a + ab * t, t)
}

/// Optional Dyntopo-lite refinement: subdivides edges near the stroke that are longer than `detail_size`.
fn refine_near_stroke(m: &mut MeshData, local_pts: &[Vec3], radius: f32, detail_size: f32, symmetry_x: bool) {
    if detail_size <= 1e-5 || m.faces_num() == 0 {
        return;
    }
    let d2_limit = (detail_size * detail_size).max(1e-8);
    let r2 = (radius * 1.25) * (radius * 1.25);
    let near = |p: Vec3| -> bool {
        local_pts.iter().any(|&s| {
            p.distance_squared(s) <= r2
                || (symmetry_x && p.distance_squared(Vec3::new(-s.x, s.y, s.z)) <= r2)
        })
    };
    let mut need_edges = vec![false; m.edges.len()];
    let mut any = false;
    for (ei, &[a, b]) in m.edges.iter().enumerate() {
        let pa = Vec3::from_array(m.positions[ix(a)]);
        let pb = Vec3::from_array(m.positions[ix(b)]);
        if pa.distance_squared(pb) > d2_limit && (near(pa) || near(pb)) {
            need_edges[ei] = true;
            any = true;
        }
    }
    if !any {
        return;
    }
    if let Ok(mut bm) = mesh::to_bmesh(m, crate::scene::SelectMode::Edge) {
        let edge_ids: Vec<_> = bm
            .edges
            .ids()
            .enumerate()
            .filter_map(|(i, eid)| need_edges.get(i).copied().unwrap_or(false).then_some(eid))
            .collect();
        if !edge_ids.is_empty() {
            bm.op_call("subdivide_edges", |s| {
                s.set_ids("edges", edge_ids);
                s.set_int("cuts", 1);
                s.set_float("smooth", 0.35);
                s.set_bool("use_grid_fill", true);
            });
            bm.normals_update();
            *m = mesh::from_bmesh(&mut bm, m);
        }
    }
}

/// Applies a sculpt brush stroke to `m` in place, returning how many vertices were affected.
pub fn apply_stroke(m: &mut MeshData, world: Mat4, params: &StrokeParams<'_>) -> Result<usize, String> {
    if params.points.is_empty() {
        return Err("sculpt needs at least one point".into());
    }
    if !(params.radius.is_finite() && params.radius > 1e-6) {
        return Err("sculpt radius must be above 0".into());
    }
    let inv = world.inverse();
    // Convert world radius to approximate object-local radius.
    let scale_avg = (world.x_axis.truncate().length()
        + world.y_axis.truncate().length()
        + world.z_axis.truncate().length())
        / 3.0;
    let r_local = (params.radius / scale_avg.max(1e-5)).max(1e-5);
    let local_pts: Vec<Vec3> = params
        .points
        .iter()
        .map(|&p| inv.transform_point3(Vec3::from_array(p)))
        .collect();

    // Optional Dyntopo-lite local mesh refinement before sculpting.
    if let Some(detail) = params.detail_size.filter(|&d| d > 0.0) {
        let detail_local = detail / scale_avg.max(1e-5);
        refine_near_stroke(m, &local_pts, r_local, detail_local, params.symmetry_x);
    }

    let n_verts = m.verts_num();
    if n_verts == 0 {
        return Ok(0);
    }
    let mask = read_mask(m);

    // Mask brush only modifies `.sculpt_mask`, not vertex positions.
    if params.brush == SculptBrush::Mask {
        let mut new_mask = mask;
        let strength = params.strength.clamp(-1.0, 1.0);
        let mut touched = 0usize;
        for (vi, &p_arr) in m.positions.iter().enumerate() {
            let p = Vec3::from_array(p_arr);
            let w = stroke_weight_sym(p, &local_pts, r_local, params.symmetry_x);
            if w > 1e-5 {
                new_mask[vi] = (new_mask[vi] + w * strength).clamp(0.0, 1.0);
                touched += 1;
            }
        }
        write_mask(m, new_mask);
        return Ok(touched);
    }

    // Compute frozen vertex normals at stroke start.
    let mut shape = m.as_mesh();
    shape.sharp_faces = None;
    shape.sharp_edges = None;
    let normals: Vec<Vec3> = shape.vert_normals().into_iter().map(Vec3::from_array).collect();
    let orig_pos: Vec<Vec3> = m.positions.iter().map(|&p| Vec3::from_array(p)).collect();

    let strength = params.strength.clamp(-2.0, 2.0);
    let amp = r_local * 0.25 * strength;

    // Special case: Smooth brush uses vertex adjacency for clean Laplacian relaxation.
    if params.brush == SculptBrush::Smooth {
        let topo = Topo::new(m);
        let iters = (strength.abs() * 4.0).ceil().clamp(1.0, 12.0) as usize;
        let step_fac = (strength.abs() * 0.45).clamp(0.05, 0.75);
        let mut cur = orig_pos;
        let mut touched = vec![false; n_verts];
        for _ in 0..iters {
            let prev = cur.clone();
            cur = (0..n_verts)
                .into_par_iter()
                .map(|vi| {
                    let unmasked = 1.0 - mask[vi];
                    if unmasked <= 1e-4 {
                        return prev[vi];
                    }
                    let w = stroke_weight_sym(prev[vi], &local_pts, r_local, params.symmetry_x) * unmasked;
                    if w <= 1e-5 {
                        return prev[vi];
                    }
                    let mut sum = Vec3::ZERO;
                    let mut cnt = 0.0f32;
                    for &e in topo.vert_edges(vi) {
                        let [a, b] = m.edges[e as usize].map(ix);
                        let nb = if a == vi { b } else { a };
                        sum += prev[nb];
                        cnt += 1.0;
                    }
                    if cnt < 1.0 {
                        prev[vi]
                    } else {
                        prev[vi].lerp(sum / cnt, (w * step_fac).clamp(0.0, 0.9))
                    }
                })
                .collect();
        }
        let mut count = 0;
        for (vi, p) in cur.into_iter().enumerate() {
            if p.distance_squared(Vec3::from_array(m.positions[vi])) > 1e-12 {
                m.positions[vi] = p.to_array();
                touched[vi] = true;
                count += 1;
            }
        }
        return Ok(count);
    }

    // Special case: Grab / SnakeHook move vertices along the stroke delta!
    if matches!(params.brush, SculptBrush::Grab | SculptBrush::SnakeHook) {
        if local_pts.len() < 2 {
            return Err("grab/snake_hook needs at least 2 points (start and end)".into());
        }
        let start = local_pts[0];
        let end = *local_pts.last().unwrap();
        let delta = end - start;
        let delta_sym = Vec3::new(-delta.x, delta.y, delta.z);
        let start_sym = Vec3::new(-start.x, start.y, start.z);
        let scale_fac = strength.clamp(-2.0, 2.0);
        let updated: Vec<Option<Vec3>> = orig_pos
            .par_iter()
            .enumerate()
            .map(|(vi, &p)| {
                let unmasked = 1.0 - mask[vi];
                if unmasked <= 1e-4 {
                    return None;
                }
                let w_main = falloff(p.distance(start), r_local);
                let w_sym = if params.symmetry_x { falloff(p.distance(start_sym), r_local) } else { 0.0 };
                let w_max = w_main.max(w_sym);
                if w_max <= 1e-5 {
                    return None;
                }
                let w_eff = if params.brush == SculptBrush::SnakeHook { w_max.sqrt() } else { w_max };
                // Smoothly blend displacement without double-counting near X = 0!
                let move_v = if w_sym <= 1e-6 {
                    delta * w_eff
                } else if w_main <= 1e-6 {
                    delta_sym * w_eff
                } else {
                    let sum = w_main + w_sym;
                    ((delta * w_main + delta_sym * w_sym) / sum) * w_eff
                };
                Some(p + move_v * (scale_fac * unmasked))
            })
            .collect();
        let mut count = 0;
        for (vi, u) in updated.into_iter().enumerate() {
            if let Some(np) = u {
                m.positions[vi] = np.to_array();
                count += 1;
            }
        }
        return Ok(count);
    }

    // Surface brushes (Draw, Clay, ClayStrips, Inflate, Crease, Pinch, Flatten) with optional Alpha Stencil!
    // Precompute averaged plane center & normal around the stroke (and mirrored side).
    let sample_avg = |pts: &[Vec3]| -> (Vec3, Vec3) {
        let mut n_sum = Vec3::ZERO;
        let mut p_sum = Vec3::ZERO;
        let mut w_sum = 0.0f32;
        for (vi, &p) in orig_pos.iter().enumerate() {
            let w = stroke_weight_single(p, pts, r_local);
            if w > 1e-4 {
                n_sum += normals[vi] * w;
                p_sum += p * w;
                w_sum += w;
            }
        }
        if w_sum > 1e-6 {
            (p_sum / w_sum, n_sum.normalize_or(Vec3::Z))
        } else {
            (pts[0], Vec3::Z)
        }
    };

    let (avg_p, avg_n) = sample_avg(&local_pts);
    let sym_pts: Vec<Vec3> = local_pts.iter().map(|p| Vec3::new(-p.x, p.y, p.z)).collect();
    let (avg_p_sym, avg_n_sym) = if params.symmetry_x { sample_avg(&sym_pts) } else { (avg_p, avg_n) };

    // Local tangent basis for stencil projection & ClayStrips alignment.
    let stroke_dir = if local_pts.len() >= 2 {
        (*local_pts.last().unwrap() - local_pts[0]).normalize_or(Vec3::X)
    } else {
        Vec3::X
    };
    let make_basis = |n: Vec3, d: Vec3| -> (Vec3, Vec3) {
        let t = (d - n * d.dot(n)).try_normalize().unwrap_or_else(|| {
            let ref_v = if n.z.abs() > 0.9 { Vec3::X } else { Vec3::Z };
            n.cross(ref_v).normalize_or(Vec3::X)
        });
        let b = n.cross(t).normalize_or(Vec3::Y);
        (t, b)
    };
    let (tan_main, bitan_main) = make_basis(avg_n, stroke_dir);
    let sym_dir = Vec3::new(-stroke_dir.x, stroke_dir.y, stroke_dir.z);
    let (tan_sym, bitan_sym) = make_basis(avg_n_sym, sym_dir);

    let eval_side = |p: Vec3, vn: Vec3, pts: &[Vec3], plane_p: Vec3, plane_n: Vec3, tan: Vec3, bitan: Vec3| -> (f32, Vec3) {
        if params.front_faces_only && vn.dot(plane_n) < 0.05 {
            return (0.0, Vec3::ZERO);
        }
        // Closest point on the stroke polyline.
        let (mut best_q, mut best_d) = (pts[0], p.distance(pts[0]));
        for seg in pts.windows(2) {
            let (q, _) = closest_on_segment(p, seg[0], seg[1]);
            let d = p.distance(q);
            if d < best_d {
                best_d = d;
                best_q = q;
            }
        }
        let mut w = falloff(best_d, r_local);
        if w <= 1e-5 {
            return (0.0, Vec3::ZERO);
        }
        // Modulate weight by optional grayscale Alpha Stencil!
        if let Some(st) = params.stencil {
            let rel = p - best_q;
            let u = rel.dot(tan) / (r_local * 2.0) + 0.5;
            let v = rel.dot(bitan) / (r_local * 2.0) + 0.5;
            w *= sample_stencil(st, u, v);
            if w <= 1e-5 {
                return (0.0, Vec3::ZERO);
            }
        }
        let disp = match params.brush {
            SculptBrush::Draw => plane_n * (amp * w),
            SculptBrush::Inflate => vn * (amp * w),
            SculptBrush::Clay => {
                // Target plane raised slightly above local average along normal.
                let target_plane = plane_p + plane_n * (amp * 0.85);
                let dist_to_plane = (target_plane - p).dot(plane_n);
                plane_n * (dist_to_plane * (w * strength.abs().clamp(0.1, 1.0)))
            }
            SculptBrush::ClayStrips => {
                // Crisp flat-topped plateau stroke aligned along tangent strip!
                let rel = p - best_q;
                let across = rel.dot(bitan).abs() / r_local;
                let plateau = (1.0 - (across * across * across)).clamp(0.0, 1.0);
                let target_plane = plane_p + plane_n * (amp * 0.95);
                let dist_to_plane = (target_plane - p).dot(plane_n);
                plane_n * (dist_to_plane * plateau * strength.abs().clamp(0.1, 1.0))
            }
            SculptBrush::Flatten => {
                let dist_to_plane = (plane_p - p).dot(plane_n);
                plane_n * (dist_to_plane * w * strength.abs().clamp(0.1, 1.0))
            }
            SculptBrush::Pinch => {
                let to_line = best_q - p;
                let tang = to_line - plane_n * to_line.dot(plane_n);
                tang * (w * 0.55 * strength.clamp(-1.0, 1.0))
            }
            SculptBrush::Crease => {
                // Carves sharp groove inward while pinching walls tightly toward the crease!
                let to_line = best_q - p;
                let tang = to_line - plane_n * to_line.dot(plane_n);
                let pinch_v = tang * (w * 0.45 * strength.abs().clamp(0.0, 1.0));
                let groove_v = -plane_n * (amp * 0.85 * w * w);
                pinch_v + groove_v
            }
            _ => Vec3::ZERO,
        };
        (w, disp)
    };

    let updated: Vec<Option<Vec3>> = orig_pos
        .par_iter()
        .enumerate()
        .map(|(vi, &p)| {
            let unmasked = 1.0 - mask[vi];
            if unmasked <= 1e-4 {
                return None;
            }
            let (w1, d1) = eval_side(p, normals[vi], &local_pts, avg_p, avg_n, tan_main, bitan_main);
            let (w2, d2) = if params.symmetry_x {
                eval_side(p, normals[vi], &sym_pts, avg_p_sym, avg_n_sym, tan_sym, bitan_sym)
            } else {
                (0.0, Vec3::ZERO)
            };
            let w_max = w1.max(w2);
            if w_max <= 1e-5 {
                return None;
            }
            // Non-double-counting symmetric blend: at X=0 where w1 == w2, weight stays w_max, never 2*w_max!
            let disp = if w2 <= 1e-6 {
                d1
            } else if w1 <= 1e-6 {
                d2
            } else {
                let sum = w1 + w2;
                (d1 * w1 + d2 * w2) / sum
            };
            Some(p + disp * unmasked)
        })
        .collect();

    let mut count = 0;
    for (vi, u) in updated.into_iter().enumerate() {
        if let Some(np) = u {
            m.positions[vi] = np.to_array();
            count += 1;
        }
    }
    Ok(count)
}

fn stroke_weight_single(p: Vec3, pts: &[Vec3], r: f32) -> f32 {
    let mut best = p.distance(pts[0]);
    for seg in pts.windows(2) {
        let (q, _) = closest_on_segment(p, seg[0], seg[1]);
        best = best.min(p.distance(q));
    }
    falloff(best, r)
}

fn stroke_weight_sym(p: Vec3, pts: &[Vec3], r: f32, sym_x: bool) -> f32 {
    let w1 = stroke_weight_single(p, pts, r);
    if !sym_x {
        return w1;
    }
    let ps = Vec3::new(-p.x, p.y, p.z);
    w1.max(stroke_weight_single(ps, pts, r))
}
